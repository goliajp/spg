//! A subquery's names resolve in its own FROM first and then in the row
//! around it, as PostgreSQL resolves them: `(select v) + 1` over `t(v
//! int)` is an integer, where reading `v` in the subquery's own empty
//! scope left it untyped and described it as text.

use alloc::vec::Vec;

use spg_sql::ast::{SelectItem, SelectStatement};
use spg_storage::{Catalog, ColumnSchema};

use super::{ExprShape, Typing, describe_select_columns_over};

/// `ns` with the outer columns appended behind its own, which a name
/// finds first. A `*` lists only the subquery's own columns, so it gets
/// none.
pub(super) fn widen(ns: &mut Vec<ColumnSchema>, s: &SelectStatement, outer: &[ColumnSchema]) {
    let star =
        |i: &SelectItem| matches!(i, SelectItem::Wildcard | SelectItem::QualifiedWildcard(_));
    if outer.is_empty() || s.items.iter().any(star) {
        return;
    }
    ns.extend(outer.iter().cloned());
}

/// The one column of a scalar subquery read in a row of `outer`; `Err`
/// when it has more than one, a statement that cannot run rather than a
/// column that cannot be typed.
pub(super) fn subquery_shape(
    inner: &SelectStatement,
    outer: &[ColumnSchema],
    cat: &Catalog,
    typing: Typing,
) -> Result<Option<ExprShape>, ()> {
    let cols = describe_select_columns_over(inner, cat, typing, &[], 0, outer);
    if cols.len() > 1 {
        return Err(());
    }
    Ok(cols.first().map(|c| ExprShape {
        name: c.name.clone(),
        ty: c.ty,
        nullable: true,
    }))
}
