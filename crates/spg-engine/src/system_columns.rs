//! System columns in a statement that joins.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;

use spg_sql::ast::{SelectStatement, TableRef};

use crate::{Engine, EngineError};

impl Engine {
    /// A join reads its relations through paths that carry no system
    /// columns, so `… JOIN b … WHERE a.ctid = '(0,1)'` found no `ctid`.
    /// When a joining statement names one, each plain table it reads
    /// becomes `(SELECT *, ctid, xmin, xmax, cmin, cmax, tableoid FROM t)
    /// AS t`, which a single-table scan answers with them appended; `t.*`
    /// still leaves them out, as it does for a table.
    pub(crate) fn expand_system_columns_in_joins(
        &self,
        stmt: &SelectStatement,
    ) -> Result<Option<SelectStatement>, EngineError> {
        let joins = stmt.from.as_ref().is_some_and(|f| !f.joins.is_empty());
        if !joins || !crate::select::references_ctid(stmt) {
            return Ok(None);
        }
        let cat = self.active_catalog();
        let mut out = stmt.clone();
        let Some(from) = out.from.as_mut() else {
            return Ok(None);
        };
        let mut changed = false;
        for t in
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table))
        {
            if !t.names_a_relation() || cat.get_written(&t.name, t.qualified).is_none() {
                continue;
            }
            let sql = format!(
                "SELECT *, ctid, xmin, xmax, cmin, cmax, tableoid FROM {}{}",
                if t.only { "ONLY " } else { "" },
                crate::bind_names::relation_sql(cat, &t.name)
            );
            let body = crate::select::parse_select_or_corrupt(&sql)?;
            let alias = t
                .alias
                .clone()
                .unwrap_or_else(|| String::from(spg_sql::namespace::relname(&t.name)));
            *t = TableRef {
                name: alias.clone(),
                alias: Some(alias),
                lateral_subquery: Some(Box::new(body)),
                ..TableRef::default()
            };
            changed = true;
        }
        Ok(changed.then_some(out))
    }
}

/// Does `e` name a system column anywhere, its subqueries included? A
/// correlated subquery reads the outer row's: `DELETE FROM t a USING t b
/// WHERE a.ctid < b.ctid` lowers to `EXISTS (… WHERE a.ctid < b.ctid)`.
pub(crate) fn mentions_system_column(e: &spg_sql::ast::Expr) -> bool {
    let (mut here, mut inside) = (false, false);
    crate::expr_analysis::visit_expr_columns_and_subqueries(
        e,
        &mut |c| here |= crate::select::is_system_column(&c.name),
        &mut |s| inside |= statement_mentions_system_column(s),
    );
    here || inside
}

fn statement_mentions_system_column(s: &SelectStatement) -> bool {
    let items = s.items.iter().filter_map(|i| match i {
        spg_sql::ast::SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let on = s
        .from
        .iter()
        .flat_map(|f| f.joins.iter().filter_map(|j| j.on.as_ref()));
    let mut exprs = items
        .chain(s.where_.iter())
        .chain(s.having.iter())
        .chain(s.group_by.iter().flatten())
        .chain(s.order_by.iter().map(|o| &o.expr))
        .chain(on);
    exprs.any(mentions_system_column)
        || s.unions
            .iter()
            .any(|(_, u)| statement_mentions_system_column(u))
}

/// `cols` with the system columns appended, as a scan appends them.
pub(crate) fn with_system_columns(
    cols: &[spg_storage::ColumnSchema],
) -> alloc::vec::Vec<spg_storage::ColumnSchema> {
    let sys = crate::select::SYSTEM_COLUMNS
        .iter()
        .zip(crate::select::SYSTEM_COLUMN_TYPES)
        .map(|(n, ty)| spg_storage::ColumnSchema::new(String::from(*n), ty, false));
    cols.iter().cloned().chain(sys).collect()
}

/// Row `i` of `table` with its system columns appended, the values a scan
/// gives them.
pub(crate) fn row_with_system_columns(
    table: &spg_storage::Table,
    i: usize,
    row: &spg_storage::Row<'static>,
    table_oid: i64,
) -> spg_storage::Row<'static> {
    use spg_storage::Value;
    let h = table.headers().get(i);
    let mut vals = row.values.clone();
    vals.extend([
        Value::Tid(0, i as u32 + 1),
        Value::Xid(h.map_or(0, |h| h.xmin as u32)),
        Value::Xid(h.map_or(0, |h| h.xmax as u32)),
        Value::Cid(0),
        Value::Cid(0),
        Value::BigInt(table_oid),
    ]);
    spg_storage::Row::new(vals)
}
