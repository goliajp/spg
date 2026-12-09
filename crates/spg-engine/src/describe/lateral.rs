//! The columns of a LATERAL subquery, which may read the items before it.

use alloc::vec::Vec;

use spg_sql::ast::{Cte, SelectItem, SelectStatement};
use spg_storage::{Catalog, ColumnSchema};

use crate::describe_sample::Typing;

/// `sub`'s columns with `outer`, the columns of the items before it, in
/// scope after its own, each arm of a set operation reading them; `None`
/// for a subquery with a `*`, which would take the outer columns too, or
/// one whose FROM cannot be described. `aliases` rename the columns
/// positionally.
pub(super) fn columns(
    sub: &SelectStatement,
    aliases: &[alloc::string::String],
    outer: &[ColumnSchema],
    catalog: &Catalog,
    typing: Typing,
    ctes: &[&Cte],
    depth: usize,
) -> Option<Vec<ColumnSchema>> {
    let out = arm(sub, aliases, outer, catalog, typing, ctes, depth)?;
    let mut rest = Vec::new();
    for (_, s) in &sub.unions {
        rest.push((arm(s, &[], outer, catalog, typing, ctes, depth)?, s));
    }
    super::set_types::unify(sub, out, rest.into_iter())
}

/// One arm of [`columns`].
fn arm(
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
