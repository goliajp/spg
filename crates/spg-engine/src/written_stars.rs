//! `SELECT *` lists the FROM items in the order written. A join may run in
//! another order, the filtered or the smaller table first, and `*` read its
//! columns in that order: `SELECT * FROM a JOIN b ON … WHERE b.q = 5` gave
//! b's columns and then a's, and an `INSERT … SELECT *` stored them so.
//! Each `*` is the items' own `q.*`, which no join order moves.

use alloc::vec::Vec;

use spg_sql::ast::{JoinKind, SelectItem, SelectStatement, TableRef};
use spg_storage::Catalog;

/// `stmt` with its `*` so written, where its first join may change sides.
pub(crate) fn pinned(stmt: &SelectStatement, cat: &Catalog) -> Option<SelectStatement> {
    let first = stmt.from.as_ref()?.joins.first()?;
    if first.kind != JoinKind::Inner || stmt.where_.is_none() || !starred(stmt) {
        return None;
    }
    let mut s = stmt.clone();
    pin(&mut s, cat);
    Some(s)
}

fn starred(s: &SelectStatement) -> bool {
    s.items.iter().any(|i| matches!(i, SelectItem::Wildcard))
}

/// Write each `*` of `s` as its FROM items' own.
pub(crate) fn pin(s: &mut SelectStatement, cat: &Catalog) {
    let Some(from) = s.from.as_ref().filter(|_| starred(s)) else {
        return;
    };
    let stars: Vec<SelectItem> = core::iter::once(&from.primary)
        .chain(from.joins.iter().map(|j| &j.table))
        .filter(|t| !columnless(t, cat))
        .map(|t| SelectItem::QualifiedWildcard(t.alias.as_ref().unwrap_or(&t.name).clone()))
        .collect();
    s.items = core::mem::take(&mut s.items)
        .into_iter()
        .flat_map(|i| match i {
            SelectItem::Wildcard => stars.clone(),
            other => alloc::vec![other],
        })
        .collect();
}

/// A FROM item with no column, whose `q.*` would name nothing.
fn columnless(t: &TableRef, cat: &Catalog) -> bool {
    match &t.lateral_subquery {
        Some(q) => q.items.is_empty(),
        None => cat
            .get_written(&t.name, t.qualified)
            .is_some_and(|t| t.schema().columns.is_empty()),
    }
}
