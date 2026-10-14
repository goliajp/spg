//! The columns of a LATERAL subquery, which may read the items before it.

use alloc::vec::Vec;

use spg_sql::ast::{Cte, SelectItem, SelectStatement};
use spg_storage::{Catalog, ColumnSchema};

use crate::describe_sample::Typing;

/// `sub`'s columns with `outer`, the columns of the items before it, in
/// scope after its own; `None` for a subquery with a `*`, which would
/// take the outer columns too, or one whose FROM cannot be described.
/// `aliases` rename the columns positionally.
pub(super) fn columns(
    sub: &SelectStatement,
    aliases: &[alloc::string::String],
    outer: &[ColumnSchema],
    catalog: &Catalog,
    typing: Typing,
    ctes: &[&Cte],
    depth: usize,
) -> Option<Vec<ColumnSchema>> {
    if sub
        .items
        .iter()
        .any(|i| !matches!(i, SelectItem::Expr { .. }))
        || !sub.unions.is_empty()
    {
        return None;
    }
    let mut scope = Vec::new();
    if let Some(from) = &sub.from {
        for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
            scope.extend(super::relation_columns(
                t,
                catalog,
                typing,
                ctes,
                depth + 1,
            )?);
        }
    }
    scope.extend(outer.iter().cloned());
    let mut out = super::describe_select_items(&sub.items, &scope, catalog, typing);
    for (c, name) in out.iter_mut().zip(aliases) {
        c.name.clone_from(name);
    }
    (out.len() == sub.items.len()).then_some(out)
}
