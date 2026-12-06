//! MERGE … RETURNING: what each action leaves, and its projection.

use alloc::vec::Vec;

use spg_sql::ast::SelectItem;
use spg_storage::{ColumnSchema, Row, Value};

use super::returning;
use crate::{CancelToken, Engine, EngineError, QueryResult};

mod projection;
pub(crate) use projection::{merge_returning_columns, merge_returning_projection};

/// a planned action whose row versions are filled in when the write succeeds
pub(super) struct MergeRetRecord {
    pub(super) action: &'static str,
    /// The row as `t.*` sees it: NEW for UPDATE/INSERT, the deleted row for DELETE.
    pub(super) target_final: Vec<Value<'static>>,
    /// Pre-image (UPDATE/DELETE); `None` (→ NULL block) for INSERT.
    pub(super) old: Option<Vec<Value<'static>>>,
    /// Post-image (UPDATE/INSERT); `None` (→ NULL block) for DELETE.
    pub(super) new: Option<Vec<Value<'static>>>,
    /// The source row that drove this action (for `s.*` references).
    pub(super) source: Vec<Value<'static>>,
    /// Where the replaced or removed row lies (UPDATE / DELETE).
    pub(super) old_pos: Option<usize>,
    /// That version and the writer that ended it, and the version written:
    /// what the system columns read.
    pub(super) old_version: Option<(returning::Version, u64)>,
    pub(super) new_version: Option<returning::Version>,
    /// The table an inserted row went to, where it is not the target.
    pub(super) table_oid: Option<i64>,
}

impl Engine {
    /// v7.39 (round 130) — project a MERGE's `RETURNING` list over the actions
    /// it took. Each `MergeRetRecord` is flattened into a synthetic row whose
    /// columns cover the target alias (`t.col` = post-image), the source alias
    /// (`s.col`), the bare target names, `OLD.*`/`NEW.*` blocks, and a
    /// `__merge_action` cell; RETURNING expressions are rewritten onto those
    /// names (`merge_action()` → `__merge_action`, `OLD.c`/`NEW.c` → the block
    /// cells) and evaluated. Matches PG18 byte-identical.
    pub(super) fn build_merge_returning(
        &self,
        target: &str,
        target_alias: &str,
        source_alias: &str,
        target_cols: &[ColumnSchema],
        source_cols: &[ColumnSchema],
        records: Vec<MergeRetRecord>,
        items: &[SelectItem],
    ) -> Result<QueryResult, EngineError> {
        let t_arity = target_cols.len();
        let (syn, projection) = merge_returning_projection(
            target_alias,
            source_alias,
            target_cols,
            source_cols,
            items,
            self.sess().speaks_mysql,
            self.active_catalog(),
        )?;
        let table_oid =
            crate::system_catalog::relation_oid(self.active_catalog(), target).unwrap_or(0);

        let columns: Vec<ColumnSchema> = projection
            .iter()
            .map(crate::select::ProjectedItem::to_column_schema)
            .collect();

        let ctx = self.ev_ctx(&syn, None);
        let cancel = CancelToken::none();
        let mut out_rows: Vec<Row<'static>> = Vec::with_capacity(records.len());
        // a BEFORE trigger can suppress a planned write
        for rec in records
            .iter()
            .filter(|r| r.old_version.is_some() || r.new_version.is_some())
        {
            let null_block = || alloc::vec![Value::Null; t_arity];
            let left = match (rec.action, rec.old_version, rec.new_version) {
                ("DELETE", Some(old), _) => Some(old),
                (_, _, Some(new)) => Some((new, 0)),
                _ => None,
            };
            let table_oid = rec.table_oid.unwrap_or(table_oid);
            let sys = match left {
                Some((v, xmax)) => returning::version_cells(v, xmax, table_oid),
                None => core::array::from_fn(|_| Value::Null),
            };
            let mut vals: Vec<Value<'static>> = Vec::with_capacity(syn.len());
            vals.extend(rec.target_final.iter().cloned()); // t.col
            vals.extend(sys.iter().cloned()); // t.ctid …
            vals.extend(rec.source.iter().cloned()); // s.col
            vals.extend(rec.target_final.iter().cloned()); // bare target col
            vals.extend(rec.old.clone().unwrap_or_else(null_block)); // __ret_old_
            vals.extend(rec.new.clone().unwrap_or_else(null_block)); // __ret_new_
            vals.push(Value::Text(rec.action.into())); // __merge_action
            vals.extend(sys); // bare ctid …
            let new = rec.new_version.map(|v| (v, 0));
            let null_row = alloc::vec![Value::Null; t_arity];
            let new_row = rec.new.as_deref().unwrap_or(&null_row);
            let old_row = rec.old.as_deref().unwrap_or(&null_row);
            vals.extend(returning::image_cells(
                rec.old_version,
                table_oid,
                target_cols,
                old_row,
            ));
            vals.extend(returning::image_cells(new, table_oid, target_cols, new_row));
            let syn_row = Row::new(vals);
            let mut proj: Vec<Value<'static>> = Vec::with_capacity(projection.len());
            for p in &projection {
                proj.push(self.eval_expr_with_correlated(&p.expr, &syn_row, &ctx, cancel, None)?);
            }
            out_rows.push(Row::new(proj));
        }
        Ok(QueryResult::Rows {
            columns,
            rows: out_rows,
        })
    }
}

/// `RETURNING *, ctid, xmin, tableoid`.
pub(super) fn stored_and_where() -> Vec<SelectItem> {
    let sys = |n: &str| SelectItem::Expr {
        expr: spg_sql::ast::Expr::Column(spg_sql::ast::ColumnName {
            token: spg_sql::ast::SrcToken::NONE,
            qualifier: None,
            name: alloc::string::String::from(n),
        }),
        alias: None,
    };
    core::iter::once(SelectItem::Wildcard)
        .chain([sys("ctid"), sys("xmin"), sys("tableoid")])
        .collect()
}
