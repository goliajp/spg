//! A MySQL result column's kind where the statement decides it. A scalar
//! subquery's value no longer shows it once an uncorrelated one has been
//! evaluated into a constant. And MySQL reads a DISTINCT or UNION result,
//! and a grouped query's keys and aggregates, back from a temporary table,
//! where it flags no number BINARY: constants, and what a grouped query
//! computes over its groups (`max(s) + 1`), stay as they are.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};
use spg_storage::ResultKind;

use crate::QueryResult;

#[derive(Clone, Copy)]
pub(crate) enum Fix {
    /// A scalar subquery's kind.
    Set(ResultKind),
    /// Read back from the temporary table.
    Regrouped,
    /// An aggregate's kind, which a shortcut that counts without
    /// aggregating (`count(*)` from the row count) leaves unset.
    Aggregate(ResultKind),
}

/// Per result column, how the statement fixes its kind; `None` when it
/// fixes none, and an empty list for every column of a DISTINCT or UNION
/// result that expands a wildcard.
pub(crate) fn of_items(stmt: &SelectStatement) -> Option<Vec<Option<Fix>>> {
    let keys = stmt.group_by.as_deref().filter(|g| !g.is_empty());
    // a DISTINCT of aggregates over no groups is one row, which MySQL reads directly
    let one_row = keys.is_none()
        && (stmt.items.iter()).any(|i| {
            matches!(i, SelectItem::Expr { expr, .. } if crate::aggregate::contains_aggregate(expr))
        });
    let whole = (stmt.distinct && !one_row) || !stmt.unions.is_empty();
    if whole
        && stmt
            .items
            .iter()
            .any(|i| !matches!(i, SelectItem::Expr { .. }))
    {
        return Some(Vec::new());
    }
    let fixes: Vec<Option<Fix>> = (stmt.items.iter())
        .map(|item| {
            let SelectItem::Expr { expr, alias } = item else {
                return None;
            };
            // a key naming the item's alias groups by the item
            let named = |key: &Expr| {
                matches!(key, Expr::Column(c) if c.qualifier.is_none()
                    && alias.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&c.name)))
            };
            let aggregate = crate::aggregate::outer_aggregates::is_aggregate_call(expr);
            // a UNION reads its constants back too; a DISTINCT does not
            let regrouped = (!matches!(expr, Expr::Literal(_)) || !stmt.unions.is_empty())
                && (whole
                    || keys.is_some_and(|k| {
                        k.contains(expr)
                            || k.iter().any(named)
                            || (aggregate && !averages(expr))
                            || over_keys(expr, k)
                    }));
            if regrouped {
                Some(Fix::Regrouped)
            } else if aggregate {
                Some(Fix::Aggregate(ResultKind::of(expr)))
            } else {
                matches!(expr, Expr::ScalarSubquery(_)).then(|| Fix::Set(ResultKind::of(expr)))
            }
        })
        .collect();
    fixes.iter().any(Option::is_some).then_some(fixes)
}

/// The result with each column's kind fixed as `of_items` found.
pub(crate) fn apply(mut result: QueryResult, fixes: Option<Vec<Option<Fix>>>) -> QueryResult {
    let (QueryResult::Rows { columns, .. }, Some(fixes)) = (&mut result, fixes) else {
        return result;
    };
    let every = fixes.is_empty();
    if !every && columns.len() != fixes.len() {
        return result;
    }
    for (i, column) in columns.iter_mut().enumerate() {
        match fixes.get(i).copied().flatten() {
            // a subquery may answer no row, so its column is nullable
            Some(Fix::Set(kind)) => (column.result_kind, column.nullable) = (kind, true),
            Some(Fix::Regrouped) => column.result_kind = regrouped(column.result_kind),
            Some(Fix::Aggregate(kind)) if column.result_kind == ResultKind::Column => {
                column.result_kind = kind;
            }
            None if every => column.result_kind = regrouped(column.result_kind),
            _ => {}
        }
    }
    result
}

/// A column an expression computes, for a shortcut that answers without the executor.
pub(crate) fn computed(
    name: alloc::string::String,
    ty: spg_storage::DataType,
) -> spg_storage::ColumnSchema {
    let mut c = spg_storage::ColumnSchema::new(name, ty, false);
    c.result_kind = ResultKind::Computed;
    c
}

/// AVG, which MySQL computes as it reads its groups back, so it is not a column of them.
fn averages(e: &Expr) -> bool {
    matches!(e, Expr::FunctionCall { name, .. } if name.eq_ignore_ascii_case("avg"))
}

/// An expression over the GROUP BY keys alone (`g + 1` by `g`), which MySQL
/// computes into the temporary table with them; a constant is not one.
fn over_keys(e: &Expr, keys: &[Expr]) -> bool {
    if crate::aggregate::contains_aggregate(e) {
        return false;
    }
    let (mut columns, mut keyed) = (0, true);
    crate::expr_analysis::visit_expr_columns_and_subqueries(
        e,
        &mut |c| {
            columns += 1;
            keyed &= keys
                .iter()
                .any(|k| matches!(k, Expr::Column(kc) if kc == c));
        },
        &mut |_| {},
    );
    columns > 0 && keyed
}

fn regrouped(kind: ResultKind) -> ResultKind {
    match kind {
        ResultKind::Computed => ResultKind::GroupedComputed,
        ResultKind::Kept => ResultKind::Column,
        kind => kind,
    }
}
