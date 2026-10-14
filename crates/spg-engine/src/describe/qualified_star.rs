//! `t.*` over a FROM of several items: the columns of `t` alone.

use alloc::vec::Vec;

use spg_sql::ast::{FromClause, SelectItem};
use spg_sql::namespace::bare_of;
use spg_storage::{Catalog, ColumnSchema};

use crate::describe_sample::Typing;

/// `items` described against `ns`, the FROM items' columns in order, of
/// which the items gave `widths` each; empty when one cannot be.
pub(super) fn items(
    items: &[SelectItem],
    from: &FromClause,
    widths: &[usize],
    ns: &[ColumnSchema],
    catalog: &Catalog,
    typing: Typing,
) -> Vec<ColumnSchema> {
    let tables = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    let mut at = 0;
    let spans: Vec<(&str, core::ops::Range<usize>)> = tables
        .zip(widths)
        .map(|(t, w)| {
            at += w;
            (t.alias.as_deref().unwrap_or(bare_of(&t.name)), at - w..at)
        })
        .collect();
    let mut out = Vec::new();
    for item in items {
        let cols = match item {
            SelectItem::QualifiedWildcard(q) => {
                match spans.iter().find(|(n, _)| *n == bare_of(q)) {
                    Some((_, r)) => ns[r.clone()].to_vec(),
                    None => return Vec::new(),
                }
            }
            other => {
                super::describe_select_items(core::slice::from_ref(other), ns, catalog, typing)
            }
        };
        if cols.is_empty() {
            return Vec::new();
        }
        out.extend(cols);
    }
    out
}
