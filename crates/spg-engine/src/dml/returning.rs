//! The RETURNING projection of INSERT, UPDATE and DELETE.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::SelectItem;
use spg_storage::{ColumnSchema, Row, StorageError, Value};

use crate::select::{SYSTEM_COLUMN_TYPES, SYSTEM_COLUMNS};
use crate::{CancelToken, Engine, EngineError, QueryResult};

mod cells;
use cells::name_system_outputs;
pub(super) use cells::{image_cells, image_columns, rename_whole_rows, version_cells};

/// Where the row version a RETURNING item reads lives, and the version
/// that wrote it: its `ctid` and `xmin`. Taken when the row is written,
/// because a vacuum before the projection may move it.
#[derive(Clone, Copy)]
pub(crate) struct Version {
    pos: usize,
    xmin: u64,
}

impl Version {
    /// From a `ctid` offset (1-based) and an `xmin`, as a RETURNING of the
    /// row reports them.
    pub(crate) const fn from_cells(offset: u32, xmin: u32) -> Self {
        Self {
            pos: offset as usize - 1,
            xmin: xmin as u64,
        }
    }

    pub(crate) fn at(table: &spg_storage::Table, pos: usize) -> Self {
        Self {
            pos,
            xmin: table.headers().get(pos).map_or(0, |h| h.xmin),
        }
    }

    pub(super) fn live_row<'a>(
        self,
        table: &'a spg_storage::Table,
        live: &spg_storage::snapshot::Snapshot,
    ) -> Option<&'a Row<'static>> {
        (table.is_row_visible(self.pos, live)
            && table
                .headers()
                .get(self.pos)
                .is_some_and(|h| h.xmin as u32 == self.xmin as u32))
        .then(|| &table.rows()[self.pos])
    }

    /// Any version, where no system column is read of it.
    pub(super) const fn unread(pos: usize) -> Self {
        Self { pos, xmin: 0 }
    }

    /// The version an insert just appended.
    pub(crate) fn last(table: &spg_storage::Table) -> Self {
        Self::at(table, table.rows().len() - 1)
    }
}

/// Everything a RETURNING row can read besides the row itself, one entry
/// per returned row.
pub(super) struct Images {
    /// The pre-image `OLD.` reads; `None` when there was no row before
    /// (INSERT), so `OLD.` reads NULL.
    pub(super) old: Option<Vec<Vec<Value<'static>>>>,
    /// The post-image `NEW.` reads; `None` when no row is left (DELETE).
    pub(super) new: Option<Vec<Vec<Value<'static>>>>,
    /// PG's `xmax` of the returned version: 0 for a version this
    /// statement wrote, nonzero for one it deleted or a conflict updated —
    /// the `(xmax = 0) AS is_new` idiom of an upsert. SPG's live headers
    /// keep xmax at 0, so the caller supplies the answer.
    pub(super) xmax: Vec<i64>,
    pub(super) versions: Vec<Version>,
    /// The version each row replaced or removed and the writer that did
    /// (its xmax), `None` for a row that had none (a plain insert): what
    /// `OLD` and its system columns read.
    pub(super) old_versions: Vec<Option<(Version, u64)>>,
    /// The rows of FROM or USING the rows joined.
    pub(super) sources: Option<super::source_rows::SourceRows>,
}

impl Engine {
    /// The composite cells of `rows` as a read of their columns answers
    /// them, where the rows hold them as they are stored.
    fn read_composites(
        &self,
        cols: &[ColumnSchema],
        rows: &mut [Vec<Value<'static>>],
    ) -> Result<(), EngineError> {
        let composite: Vec<usize> = (0..cols.len())
            .filter(|&i| cols[i].user_composite_type.is_some())
            .collect();
        let ctx = self.ev_ctx(cols, None);
        for values in rows.iter_mut().filter(|_| !composite.is_empty()) {
            let mut row = Row::new(core::mem::take(values));
            for &i in &composite {
                row.values[i] = crate::eval::column_at(i, &row, &ctx)?;
            }
            *values = row.values;
        }
        Ok(())
    }

    /// The rows of `RETURNING items` over `default_rows` — the post-images
    /// of an INSERT or UPDATE, the pre-images of a DELETE.
    ///
    /// The statement's `alias`, when it gave one, qualifies expressions and
    /// `alias.*`; the catalog lookup takes the real name. `OLD.col` and
    /// `NEW.col` (PG18), the system columns and the whole `OLD` / `NEW`
    /// rows are served from a synthetic row: `[table | __ret_old_<c> |
    /// __ret_new_<c> | system columns | old's and new's system columns and
    /// rows]`. A side with no row reads NULL throughout.
    pub(super) fn build_returning(
        &self,
        table_name: &str,
        alias: Option<&str>,
        items: &[SelectItem],
        mut default_rows: Vec<Vec<Value<'static>>>,
        mut images: Images,
    ) -> Result<QueryResult, EngineError> {
        let table = self.active_catalog().get(table_name).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound {
                name: table_name.into(),
            })
        })?;
        let schema_cols = table.schema().columns.clone();
        self.read_composites(&schema_cols, &mut default_rows)?;
        for rows in [&mut images.old, &mut images.new].into_iter().flatten() {
            self.read_composites(&schema_cols, rows)?;
        }
        // Output columns come from the ORIGINAL items: `derive_output_columns`
        // resolves `OLD.v` / `NEW.v` by name (ignoring the qualifier) to v's
        // name + type, matching PG.
        let qualifier = alias.unwrap_or(table_name);
        let mut columns = self.derive_output_columns(items, &schema_cols, qualifier);
        cells::name_as_postgres(items, schema_cols.len(), &mut columns);

        let sources = images.sources;
        let read = sources.as_ref().and_then(|s| s.returning.clone());
        let mut items_rw = read.unwrap_or_else(|| items.to_vec());
        let mut uses_old_new = false;
        for it in &mut items_rw {
            match it {
                SelectItem::Expr { expr, .. } => {
                    uses_old_new |= rename_whole_rows(expr, &schema_cols);
                    uses_old_new |= super::rewrite_returning_old_new(expr);
                }
                SelectItem::QualifiedWildcard(q) => {
                    let ql = q.to_ascii_lowercase();
                    uses_old_new |= ql == "old" || ql == "new";
                }
                SelectItem::Wildcard => {}
            }
        }
        // A user column of a system column's name wins, as it does in a scan.
        let system: [bool; 6] =
            SYSTEM_COLUMNS.map(|s| !schema_cols.iter().any(|c| c.name.eq_ignore_ascii_case(s)));
        let uses_system = items.iter().any(|i| match i {
            SelectItem::Expr { expr, .. } => crate::select::expr_references_ctid(expr),
            _ => false,
        }) && system.contains(&true);
        if uses_system || uses_old_new {
            let names = (qualifier, table.schema().name.as_str());
            name_system_outputs(items, &schema_cols, names, &system, &mut columns);
        }
        // a partition listing its columns in its own order shows the parent's
        let cat = self.active_catalog();
        let shown =
            (cat.get(table_name)).and_then(|t| crate::partition::attach_columns::reordered(cat, t));
        let mut whole = false;
        for it in items_rw.iter_mut().filter(|_| shown.is_some()) {
            if let SelectItem::Expr { expr, .. } = it {
                whole |= cells::rename_own_row(expr, &schema_cols, qualifier);
            }
        }
        if !uses_old_new && !uses_system && sources.is_none() && !whole {
            let mut out_rows: Vec<Row<'static>> = Vec::with_capacity(default_rows.len());
            for values in default_rows {
                let row = Row::new(values);
                let projected = self.project_row_simple(&row, items, &schema_cols, qualifier)?;
                out_rows.push(projected);
            }
            return Ok(QueryResult::Rows {
                columns,
                rows: out_rows,
            });
        }

        let arity = schema_cols.len();
        for it in &mut items_rw {
            if let SelectItem::Expr { expr, .. } = it {
                whole |= cells::rename_own_row(expr, &schema_cols, qualifier);
            }
        }
        let mut syn_schema = schema_cols.clone();
        for c in &schema_cols {
            let mut oc = c.clone();
            oc.name = alloc::format!("__ret_old_{}", c.name);
            syn_schema.push(oc);
        }
        for c in &schema_cols {
            let mut nc = c.clone();
            nc.name = alloc::format!("__ret_new_{}", c.name);
            syn_schema.push(nc);
        }
        let table_oid =
            crate::system_catalog::relation_oid(self.active_catalog(), table_name).unwrap_or(0);
        if uses_system {
            for ((name, ty), _) in SYSTEM_COLUMNS
                .iter()
                .zip(SYSTEM_COLUMN_TYPES)
                .zip(system)
                .filter(|(_, on)| *on)
            {
                syn_schema.push(ColumnSchema::new(String::from(*name), ty, false));
            }
        }
        if uses_old_new {
            image_columns(&mut syn_schema);
        }
        syn_schema.extend(sources.iter().flat_map(|s| s.columns.iter().cloned()));
        if whole {
            let key = table.schema().name.clone();
            syn_schema.push(crate::select::whole_row_projection_schema(
                cells::OWN_ROW,
                key,
            ));
        }
        let n = default_rows.len();
        let null_block = || alloc::vec![alloc::vec![Value::Null; arity]; n];
        let old_rows = images.old.unwrap_or_else(null_block);
        let has_new = images.new.is_some();
        let new_rows = images.new.unwrap_or_else(null_block);
        let ctx = self.ev_ctx(&syn_schema, Some(qualifier));
        let cancel = CancelToken::none();
        let mut out_rows: Vec<Row<'static>> = Vec::with_capacity(n);
        for i in 0..n {
            let mut syn_vals = default_rows[i].clone();
            syn_vals.extend(old_rows[i].iter().cloned());
            syn_vals.extend(new_rows[i].iter().cloned());
            if uses_system {
                let v = images.versions[i];
                syn_vals.extend(
                    version_cells(v, images.xmax[i] as u64, table_oid)
                        .into_iter()
                        .zip(system)
                        .filter_map(|(c, on)| on.then_some(c)),
                );
            }
            if uses_old_new {
                let old = images.old_versions.get(i).copied().flatten();
                let new = has_new.then(|| (images.versions[i], images.xmax[i] as u64));
                for (v, row) in [(old, &old_rows[i]), (new, &new_rows[i])] {
                    syn_vals.extend(image_cells(v, table_oid, &schema_cols, row));
                }
            }
            let was = images.old_versions.get(i).copied().flatten();
            if let (Some(src), Some((v, _))) = (&sources, was) {
                syn_vals.extend(src.row(v.pos));
            }
            if whole {
                syn_vals.push(cells::row_value(&schema_cols, &default_rows[i], shown));
            }
            let syn_row = Row::new(syn_vals);
            let mut vals: Vec<Value<'static>> = Vec::with_capacity(items_rw.len());
            for it in &items_rw {
                match it {
                    // A bare wildcard expands to the table's columns only,
                    // never the synthetic blocks.
                    SelectItem::Wildcard => vals.extend(default_rows[i].iter().cloned()),
                    SelectItem::QualifiedWildcard(q) => match q.to_ascii_lowercase().as_str() {
                        "old" => vals.extend(old_rows[i].iter().cloned()),
                        "new" => vals.extend(new_rows[i].iter().cloned()),
                        _ => vals.extend(default_rows[i].iter().cloned()),
                    },
                    SelectItem::Expr { expr, .. } => {
                        vals.push(
                            self.eval_expr_with_correlated(expr, &syn_row, &ctx, cancel, None)?,
                        );
                    }
                }
            }
            out_rows.push(Row::new(vals));
        }
        Ok(QueryResult::Rows {
            columns,
            rows: out_rows,
        })
    }
}
