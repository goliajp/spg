//! A FROM item's whole row in a grouped query.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, ColumnName, Expr, SelectItem, SelectStatement};
use spg_storage::ColumnSchema;

/// The names FROM items of `stmt` are read whole by (`to_json(b)`), none
/// a column of the input also has: listed as input columns, so a whole
/// row outside an aggregate is refused as ungrouped, as `b.*`.
pub(super) fn whole_rows(
    stmt: &spg_sql::ast::SelectStatement,
    columns: &[ColumnSchema],
) -> Vec<ColumnSchema> {
    let Some(from) = &stmt.from else {
        return Vec::new();
    };
    let items = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    items
        .map(|t| {
            t.alias.clone().unwrap_or_else(|| {
                alloc::string::String::from(spg_sql::namespace::relname(&t.name))
            })
        })
        .filter(|n| !columns.iter().any(|c| c.name.eq_ignore_ascii_case(n)))
        .map(|n| ColumnSchema::new(n, spg_storage::DataType::Text, true))
        .collect()
}

/// `stmt` with each whole row read outside an aggregate spelled as its
/// columns, `ROW(b.id, b.y)::fk`, where the grouped primary key of `keyed`
/// (the qualifiers it determines) licenses them all. `None` when there is
/// none to spell.
pub(super) fn spell_whole_rows(
    stmt: &SelectStatement,
    keyed: &[String],
    columns: &[ColumnSchema],
    catalog: Option<&spg_storage::Catalog>,
) -> Option<SelectStatement> {
    let cat = catalog?;
    let from = stmt.from.as_ref()?;
    let items = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    let rows: Vec<(String, String)> = items
        .filter(|t| t.names_a_relation())
        .map(|t| {
            let shown = t
                .alias
                .clone()
                .unwrap_or_else(|| String::from(spg_sql::namespace::relname(&t.name)));
            (shown, t.name.clone())
        })
        .filter(|(n, _)| !columns.iter().any(|c| c.name.eq_ignore_ascii_case(n)))
        .filter(|(n, _)| keyed.iter().any(|k| k.eq_ignore_ascii_case(n)))
        .collect();
    if rows.is_empty() {
        return None;
    }
    let spelled = |n: &str| -> Option<Expr> {
        let (alias, key) = rows.iter().find(|(r, _)| r.eq_ignore_ascii_case(n))?;
        let t = cat.get(key)?;
        let fields = (t.schema().columns.iter())
            .map(|c| {
                Expr::Column(ColumnName {
                    qualifier: Some(alias.clone()),
                    ..ColumnName::bare(c.name.clone())
                })
            })
            .collect();
        Some(Expr::Cast {
            expr: Box::new(Expr::FunctionCall {
                syntax: spg_sql::ast::CallSyntax::Written,
                name: String::from("row"),
                args: fields,
            }),
            target: CastTarget::Named(key.clone()),
        })
    };
    let mut out = stmt.clone();
    let mut changed = false;
    for item in &mut out.items {
        if let SelectItem::Expr { expr, .. } = item {
            changed |= spell(expr, &spelled);
        }
    }
    changed.then_some(out)
}

/// `e` with its whole rows outside aggregates spelled; whether there was one.
fn spell(e: &mut Expr, spelled: &dyn Fn(&str) -> Option<Expr>) -> bool {
    match e {
        Expr::Column(c) if c.qualifier.is_none() => match spelled(&c.name) {
            Some(row) => {
                *e = row;
                true
            }
            None => false,
        },
        Expr::FunctionCall { name, .. } if super::is_aggregate_name(&name.to_ascii_lowercase()) => {
            false
        }
        Expr::AggregateOrdered { .. }
        | Expr::ScalarSubquery(_)
        | Expr::Exists { .. }
        | Expr::InSubquery { .. } => false,
        Expr::FunctionCall { args, .. } => {
            args.iter_mut().fold(false, |a, x| spell(x, spelled) | a)
        }
        Expr::Binary { lhs, rhs, .. } => spell(lhs, spelled) | spell(rhs, spelled),
        Expr::Unary { expr, .. }
        | Expr::Cast { expr, .. }
        | Expr::IsNull { expr, .. }
        | Expr::FieldAccess { base: expr, .. } => spell(expr, spelled),
        _ => false,
    }
}
