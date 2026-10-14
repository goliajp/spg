//! A view over a set operation, laid out arm by arm.

use super::*;

/// A set operation whose arms are all joined the same way (`UNION`,
/// `UNION ALL`, `EXCEPT`), as PostgreSQL lays it out: each arm on lines
/// of its own, its columns named by their relation, a later arm's columns
/// named as the first arm's, and an untyped string constant cast to text.
/// `INTERSECT`, which PostgreSQL nests in parentheses, is not laid out.
pub(super) fn set_operation_text(
    stmt: &spg_sql::ast::SelectStatement,
    cat: Option<&spg_storage::Catalog>,
    qualify_in: Option<&spg_storage::Catalog>,
    pretty: bool,
) -> Option<String> {
    use spg_sql::ast::UnionKind as K;
    let word = match stmt.unions.first()?.0 {
        K::Distinct => "UNION",
        K::All => "UNION ALL",
        K::Except => "EXCEPT",
        K::ExceptAll => "EXCEPT ALL",
        _ => return None,
    };
    let first_kind = stmt.unions.first()?.0;
    if stmt.unions.iter().any(|(k, _)| *k != first_kind) {
        return None;
    }
    let mut first = stmt.clone();
    first.unions.clear();
    first.order_by.clear();
    let names: Vec<String> = first.items.iter().map(output_name).collect::<Option<_>>()?;
    let arms = core::iter::once(first).chain(stmt.unions.iter().map(|(_, a)| a.clone()));
    let mut parts = Vec::new();
    for (n, mut arm) in arms.enumerate() {
        qualify_columns(&mut arm);
        cast_string_constants(&mut arm);
        parts.push(select_text(
            &arm,
            cat,
            qualify_in,
            pretty,
            (n > 0).then_some(&names[..]),
        )?);
    }
    Some(parts.join(&alloc::format!("\n{word}\n")))
}

/// The name an output column takes: its alias, or its column's name.
pub(super) fn output_name(item: &spg_sql::ast::SelectItem) -> Option<String> {
    match item {
        spg_sql::ast::SelectItem::Expr { alias: Some(a), .. } => Some(a.clone()),
        spg_sql::ast::SelectItem::Expr {
            expr: spg_sql::ast::Expr::Column(c),
            ..
        } => Some(c.name.clone()),
        _ => None,
    }
}

/// Name every bare column of `arm` by its one relation, as PostgreSQL does
/// in an arm of a set operation (`t.x`).
fn qualify_columns(arm: &mut spg_sql::ast::SelectStatement) {
    let Some(from) = arm.from.as_ref().filter(|f| f.joins.is_empty()) else {
        return;
    };
    let rel = from
        .primary
        .alias
        .clone()
        .unwrap_or_else(|| from.primary.name.clone());
    let mut exprs: Vec<&mut spg_sql::ast::Expr> = arm
        .items
        .iter_mut()
        .filter_map(|i| match i {
            spg_sql::ast::SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        })
        .collect();
    exprs.extend(arm.where_.iter_mut());
    for e in exprs {
        let _: Result<(), ()> = e.for_each_node_mut(
            &mut |n| {
                if let spg_sql::ast::Expr::Column(c) = n
                    && c.qualifier.is_none()
                {
                    c.qualifier = Some(rel.clone());
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
    }
}

/// An output column that is an untyped string constant is text, as a set
/// operation resolves it (`'b'::text`).
fn cast_string_constants(arm: &mut spg_sql::ast::SelectStatement) {
    for item in &mut arm.items {
        if let spg_sql::ast::SelectItem::Expr { expr, .. } = item
            && matches!(
                expr,
                spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::String(_))
            )
        {
            *expr = spg_sql::ast::Expr::Cast {
                expr: alloc::boxed::Box::new(expr.clone()),
                target: spg_sql::ast::CastTarget::Text,
            };
        }
    }
}
