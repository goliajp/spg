//! Names for the FROM subqueries a routine body wrote without an alias,
//! as PostgreSQL 18.6 prints them: `unnamed_subquery`, then
//! `unnamed_subquery_1`, `_2`, … for each next one a query reaches, so
//! no two items it can see share a name and each column is written with
//! the item it reads.
//!
//! A query's names are its FROM items' and those of every query around
//! it. A query nested in another, in FROM, in an expression or in a WITH
//! query, is named after the one around it; an arm of a set operation
//! sees only the names around the whole operation. One difference from
//! PostgreSQL: a name the user wrote is kept, and the unnamed items take
//! the next free ones, where PostgreSQL numbers every item in FROM order
//! and may renumber the user's.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CteBody, Expr, FromSlot, SelectItem, SelectStatement, TableRef};

const UNNAMED: &str = "unnamed_subquery";

/// Name each unaliased FROM subquery of `s` and of the queries in it.
pub(super) fn name_unnamed_subqueries(s: &mut SelectStatement) {
    name_query(s, &mut Vec::new());
}

/// `seen` holds the names of the queries around `s`; it is left as it
/// was found.
fn name_query(s: &mut SelectStatement, seen: &mut Vec<String>) {
    let around = seen.len();
    let set_operation = !s.unions.is_empty();
    if !set_operation {
        name_from(s, seen);
    }
    for cte in &mut s.ctes {
        if let CteBody::Select(q) = &mut cte.body {
            name_query(q, seen);
        }
    }
    if set_operation {
        seen.truncate(around);
        name_from(s, seen);
    }
    for_each_own_expr(s, &mut |e| {
        let Ok(()) = e.for_each_subquery_mut::<core::convert::Infallible>(&mut |sub| {
            name_query(sub, seen);
            Ok(())
        });
    });
    for t in from_items(s) {
        let Ok(()) = t.try_for_each_slot_mut::<core::convert::Infallible>(&mut |slot| {
            if let FromSlot::Select(q) = slot {
                name_query(q, seen);
            }
            Ok(())
        });
    }
    seen.truncate(around);
    for (_, peer) in &mut s.unions {
        name_query(peer, seen);
    }
}

/// Add the names of `s`'s FROM items to `seen`: first those written,
/// then a free one for each unnamed subquery, in order.
fn name_from(s: &mut SelectStatement, seen: &mut Vec<String>) {
    for t in from_items(s) {
        if !unnamed(t) {
            seen.push(t.alias.clone().unwrap_or_else(|| bare(&t.name)));
        }
    }
    let mut counter = 0;
    for t in from_items(s) {
        if !unnamed(t) {
            continue;
        }
        let mut name = String::from(UNNAMED);
        while seen.contains(&name) {
            counter += 1;
            name = alloc::format!("{UNNAMED}_{counter}");
        }
        t.alias = Some(name.clone());
        t.name.clone_from(&name);
        seen.push(name);
    }
}

fn unnamed(t: &TableRef) -> bool {
    t.lateral_subquery.is_some() && t.alias.is_none()
}

/// A relation's name without its schema, as it names its columns.
fn bare(name: &str) -> String {
    let last = name.rsplit('.').next().unwrap_or(name);
    String::from(last)
}

fn from_items(s: &mut SelectStatement) -> impl Iterator<Item = &mut TableRef> {
    s.from.iter_mut().flat_map(|from| {
        core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table))
    })
}

/// The expressions of `s` itself, not those of the queries in its FROM,
/// its WITH queries or the other arms of its set operation.
fn for_each_own_expr(s: &mut SelectStatement, f: &mut impl FnMut(&mut Expr)) {
    for item in &mut s.items {
        if let SelectItem::Expr { expr, .. } = item {
            f(expr);
        }
    }
    if let Some(from) = &mut s.from {
        for j in &mut from.joins {
            if let Some(on) = &mut j.on {
                f(on);
            }
        }
    }
    for t in from_items(s) {
        let Ok(()) = t.try_for_each_slot_mut::<core::convert::Infallible>(&mut |slot| {
            if let FromSlot::Expr(e) = slot {
                f(e);
            }
            Ok(())
        });
    }
    let groups = s.group_by.iter_mut().flatten();
    for e in s.where_.iter_mut().chain(groups).chain(&mut s.having) {
        f(e);
    }
    for o in &mut s.order_by {
        f(&mut o.expr);
    }
    for n in crate::limit_expr::open_counts_mut(s) {
        f(n);
    }
}
