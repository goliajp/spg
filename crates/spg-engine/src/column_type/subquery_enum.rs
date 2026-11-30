//! A scalar subquery is of its one column's type, an enum's too.

use super::ProjectedUserType;

/// Whether `expr` is a scalar subquery of an enum, which `out` then names.
pub(super) fn told(
    out: &mut ProjectedUserType,
    cat: Option<&spg_storage::Catalog>,
    expr: &spg_sql::ast::Expr,
) -> bool {
    let (Some(cat), spg_sql::ast::Expr::ScalarSubquery(q)) = (cat, expr) else {
        return false;
    };
    let typing = crate::describe_sample::Typing::Static;
    let first = crate::describe::describe_select_columns(q, cat, typing, &[], 0)
        .into_iter()
        .next();
    out.enum_type = first.and_then(|c| c.user_enum_type);
    out.enum_type.is_some()
}
