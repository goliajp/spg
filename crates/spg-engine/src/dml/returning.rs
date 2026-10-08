//! The RETURNING projection of INSERT, UPDATE and DELETE.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem};
use spg_storage::{ColumnSchema, Row, StorageError, Value};

use crate::select::{SYSTEM_COLUMN_TYPES, SYSTEM_COLUMNS};
use crate::{CancelToken, Engine, EngineError, QueryResult};

/// Where the row version a RETURNING item reads lives, and the version
/// that wrote it: its `ctid` and `xmin`. Taken when the row is written,
/// because a vacuum before the projection may move it.
#[derive(Clone, Copy)]
pub(crate) struct Version {
    pos: usize,
    xmin: u64,
}

impl Version {
    pub(crate) fn at(table: &spg_storage::Table, pos: usize) -> Self {
        Self {
            pos,
            xmin: table.headers().get(pos).map_or(0, |h| h.xmin),
        }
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
}

impl Engine {
    /// The rows of `RETURNING items` over `default_rows` — the post-images
    /// of an INSERT or UPDATE, the pre-images of a DELETE.
    ///
    /// The statement's `alias`, when it gave one, qualifies expressions and
    /// `alias.*`; the catalog lookup takes the real name. `OLD.col` and
    /// `NEW.col` (PG18) and the system columns are served from a synthetic
    /// row: `[table | __ret_old_<c> | __ret_new_<c> | system columns]`.
    pub(super) fn build_returning(
        &self,
        table_name: &str,
        alias: Option<&str>,
        items: &[SelectItem],
        default_rows: Vec<Vec<Value<'static>>>,
        images: Images,
    ) -> Result<QueryResult, EngineError> {
        let table = self.active_catalog().get(table_name).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound {
                name: table_name.into(),
            })
        })?;
        let schema_cols = table.schema().columns.clone();
        // Output columns come from the ORIGINAL items: `derive_output_columns`
        // resolves `OLD.v` / `NEW.v` by name (ignoring the qualifier) to v's
        // name + type, matching PG.
        let qualifier = alias.unwrap_or(table_name);
        let mut columns = self.derive_output_columns(items, &schema_cols, qualifier);

        let mut items_rw = items.to_vec();
        let mut uses_old_new = false;
        for it in &mut items_rw {
            match it {
                SelectItem::Expr { expr, .. } => {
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
        if uses_system {
            name_system_outputs(items, &schema_cols, qualifier, &system, &mut columns);
        }
        if !uses_old_new && !uses_system {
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
        let n = default_rows.len();
        let null_block = || alloc::vec![alloc::vec![Value::Null; arity]; n];
        let old_rows = images.old.unwrap_or_else(null_block);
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
                // One block, offsets from 1, as a scan numbers them; no
                // per-statement command ids, so cmin and cmax read 0.
                let cells = [
                    Value::Tid(0, v.pos as u32 + 1),
                    Value::Xid(v.xmin as u32),
                    Value::Xid(images.xmax[i] as u32),
                    Value::Cid(0),
                    Value::Cid(0),
                    Value::BigInt(table_oid),
                ];
                syn_vals.extend(
                    cells
                        .into_iter()
                        .zip(system)
                        .filter_map(|(c, on)| on.then_some(c)),
                );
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

/// A bare system column in the list is named and typed as PG describes
/// it — `ctid` a tid, `xmax` an xid — which `derive_output_columns`
/// cannot do, the name not being in the table's schema.
fn name_system_outputs(
    items: &[SelectItem],
    schema_cols: &[ColumnSchema],
    qualifier: &str,
    system: &[bool; 6],
    columns: &mut [ColumnSchema],
) {
    let mut out_i = 0usize;
    for it in items {
        match it {
            SelectItem::Wildcard | SelectItem::QualifiedWildcard(_) => {
                out_i += schema_cols.len();
            }
            SelectItem::Expr { expr, alias } => {
                if let Expr::Column(c) = expr
                    && c.qualifier
                        .as_deref()
                        .is_none_or(|q| q.eq_ignore_ascii_case(qualifier))
                    && let Some(k) = SYSTEM_COLUMNS
                        .iter()
                        .position(|s| c.name.eq_ignore_ascii_case(s))
                    && system[k]
                    && let Some(col) = columns.get_mut(out_i)
                {
                    *col = ColumnSchema::new(
                        alias
                            .clone()
                            .unwrap_or_else(|| String::from(SYSTEM_COLUMNS[k])),
                        SYSTEM_COLUMN_TYPES[k],
                        false,
                    );
                }
                out_i += 1;
            }
        }
    }
}
