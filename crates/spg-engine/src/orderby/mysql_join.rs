//! Collation for a joined MySQL sort key derived from one source column.
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, JoinKind, Literal, OrderBy, SelectStatement};
use spg_storage::DataType;

use crate::collate::Collated;
use crate::eval::{EvalContext, locate_column};

pub(crate) fn concat_collations(
    stmt: &SelectStatement,
    order: &[OrderBy],
    ctx: &EvalContext<'_>,
) -> Vec<Option<Collated>> {
    if !ctx.mysql_dialect || !order.iter().any(|term| concat_column(term).is_some()) {
        return Vec::new();
    }
    let Some(from) = &stmt.from else {
        return Vec::new();
    };
    let [join] = from.joins.as_slice() else {
        return Vec::new();
    };
    if !matches!(join.kind, JoinKind::Inner | JoinKind::Left)
        || join.on.is_none()
        || !super::mysql_distinct::ordinary_mysql_order(stmt)
        || ![&from.primary, &join.table].iter().all(|table| {
            table.names_a_relation()
                && ctx
                    .catalog
                    .is_some_and(|cat| cat.get_written(&table.name, table.qualified).is_some())
        })
    {
        return Vec::new();
    }
    order
        .iter()
        .map(|term| concat_collation(term, ctx))
        .collect()
}

fn concat_collation(term: &OrderBy, ctx: &EvalContext<'_>) -> Option<Collated> {
    let pos = locate_column(concat_column(term)?, ctx).ok()??;
    let column = &ctx.columns[pos];
    if !matches!(column.ty, DataType::Text | DataType::Varchar(_)) {
        return None;
    }
    let name = term
        .collation
        .as_deref()
        .or(column.collation_name.as_deref())?;
    if !name.eq_ignore_ascii_case("utf8mb4_bin") {
        return None;
    }
    Collated::mysql_binary_sort(name)
}

fn concat_column(term: &OrderBy) -> Option<&ColumnName> {
    let Expr::FunctionCall { name, args, .. } = &term.expr else {
        return None;
    };
    if term
        .collation
        .as_ref()
        .is_some_and(|name| !name.eq_ignore_ascii_case("utf8mb4_bin"))
        || !name.eq_ignore_ascii_case("concat")
        || args.len() < 2
    {
        return None;
    }
    let mut column = None;
    for arg in args {
        match arg {
            Expr::Column(c) if column.is_none() => column = Some(c),
            Expr::Literal(Literal::String(_)) => {}
            _ => return None,
        }
    }
    column
}
