//! A FROM item's whole row in a grouped query.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, ColumnName, Expr, SelectItem, SelectStatement};
use spg_storage::ColumnSchema;

use crate::eval::EvalContext;

/// The user type `array_agg(arg)` holds values of, or the row type of the
/// FROM item `arg` names, noted on the column `col` of its result.
pub(super) fn elements(arg: &Expr, col: &mut ColumnSchema, ctx: &EvalContext<'_>) {
    let Expr::Column(c) = arg else {
        use crate::column_type::anon_record::{Of, of};
        match of(ctx.catalog, arg, ctx.columns) {
            Some((Of::Fields(f), false)) => {
                (col.record_fields, col.ty) = (Some(f), spg_storage::DataType::TextArray);
            }
            Some((Of::Type(key), false)) => col.user_composite_type = Some(key),
            _ => {}
        }
        return;
    };
    if let Some(src) = ctx.columns.iter().find(|sc| sc.name == c.name) {
        col.user_enum_type.clone_from(&src.user_enum_type);
        col.user_domain_type.clone_from(&src.user_domain_type);
        col.user_composite_type.clone_from(&src.user_composite_type);
        return;
    }
    let row = crate::row_typeof::whole_row(c, ctx);
    col.user_composite_type = row
        .zip(ctx.catalog)
        .and_then(|(written, cat)| crate::system_catalog::row_types::row_type_key(cat, &written));
}

/// Each expression of `stmt` a group's row answers.
fn outputs(stmt: &SelectStatement) -> impl Iterator<Item = &Expr> {
    let items = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    items
        .chain(&stmt.having)
        .chain(stmt.order_by.iter().map(|o| &o.expr))
}

/// The name a FROM item is read by: its alias, which is a relation's key
/// where a parent's children are read for it, or the relation's own name.
fn read_as(t: &spg_sql::ast::TableRef) -> &str {
    match &t.alias {
        Some(a) => spg_sql::namespace::bare_of(a),
        None => spg_sql::namespace::relname(&t.name),
    }
}

/// The FROM items of `stmt` an output reads whole (`to_json(b)`), each a
/// name no column of the input has.
pub(super) fn read_whole(stmt: &SelectStatement, columns: &[ColumnSchema]) -> Vec<String> {
    let Some(from) = &stmt.from else {
        return Vec::new();
    };
    let items = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    let names: Vec<&str> = items.map(read_as).collect();
    let mut read: Vec<String> = Vec::new();
    for e in outputs(stmt) {
        crate::describe::walk_expr(e, &mut |n| {
            if let Expr::Column(c) = n
                && c.qualifier.is_none()
                && names.iter().any(|t| t.eq_ignore_ascii_case(&c.name))
                && !columns.iter().any(|s| s.name.eq_ignore_ascii_case(&c.name))
                && !read.iter().any(|r| r.eq_ignore_ascii_case(&c.name))
            {
                read.push(c.name.clone());
            }
        });
    }
    read
}

/// `columns` with the rows `whole` among them, so that one outside an
/// aggregate is refused as ungrouped, as `b.*`.
pub(super) fn as_inputs<'c>(
    columns: &'c [ColumnSchema],
    whole: &[String],
) -> Cow<'c, [ColumnSchema]> {
    // a release before 9.2.0 refused no ungrouped whole row before a row
    if whole.is_empty() || crate::replay_mode::older_release() {
        return Cow::Borrowed(columns);
    }
    let row = |n: &String| ColumnSchema::new(n.clone(), spg_storage::DataType::Text, true);
    Cow::Owned(
        columns
            .iter()
            .cloned()
            .chain(whole.iter().map(row))
            .collect(),
    )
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
        .map(|t| (String::from(read_as(t)), t.name.clone()))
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
    if let Some(h) = &mut out.having {
        changed |= spell(h, &spelled);
    }
    for o in &mut out.order_by {
        changed |= spell(&mut o.expr, &spelled);
    }
    changed.then_some(out)
}

/// `e` with its whole rows outside aggregates spelled; whether there was one.
fn spell(e: &mut Expr, spelled: &dyn Fn(&str) -> Option<Expr>) -> bool {
    let mut changed = false;
    crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| match n {
        Expr::Column(c) if c.qualifier.is_none() => {
            if let Some(row) = spelled(&c.name) {
                *n = row;
                changed = true;
            }
            true
        }
        Expr::FunctionCall { name, .. } => super::is_aggregate_name(&name.to_ascii_lowercase()),
        Expr::AggregateOrdered { .. }
        | Expr::ScalarSubquery(_)
        | Expr::Exists { .. }
        | Expr::InSubquery { .. } => true,
        _ => false,
    });
    changed
}
