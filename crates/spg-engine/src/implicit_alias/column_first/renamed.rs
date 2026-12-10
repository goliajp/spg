//! A FROM item given another name, so that an outer item of its name can be
//! written in its query: `(select upper(b) from nr b) from nq b` reads the
//! outer `b.b`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CteBody, Expr, FromSlot, LimitExpr, SelectItem, SelectStatement};
use spg_sql::namespace::bare_of;

use super::level::Level;

/// `name_1` and so on, taken by no item around `s` and written nowhere in it.
pub(super) fn free_name(s: &SelectStatement, name: &str, level: &Level<'_>) -> String {
    let text = alloc::format!("{s}");
    let mut to = alloc::format!("{name}_1");
    while text.contains(&to) || (level.around()).any(|o| o.name.eq_ignore_ascii_case(&to)) {
        to.push_str("_1");
    }
    to
}

/// Name the `n`th item of `s` `to`, and every reference to it.
pub(super) fn rename(s: &mut SelectStatement, n: usize, to: &str) {
    let Some(from) = &mut s.from else {
        return;
    };
    let t = match n {
        0 => &mut from.primary,
        _ => &mut from.joins[n - 1].table,
    };
    let key = t.alias.clone().unwrap_or_else(|| t.name.clone());
    let old = &[String::from(bare_of(&key)), key];
    t.alias = Some(String::from(to));
    t.alias_is_written_name = false;
    own(s, old, to, Some(n));
    slots(s, old, to, Some(n));
}

fn expr(e: &mut Expr, old: &[String], to: &str) {
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            if let Expr::Column(c) = n {
                if c.qualifier.as_ref().is_some_and(|q| old.contains(q)) {
                    c.qualifier = Some(String::from(to));
                } else if c.qualifier.is_none() && c.token.is_whole_row() && old.contains(&c.name) {
                    c.name = String::from(to);
                }
            }
            Ok(())
        },
        &mut |sub| {
            nested(sub, old, to);
            Ok(())
        },
    );
}

/// The expressions of `s`'s own clauses; of the ONs only those that see
/// `item`, when it is one of `s`'s own: another names an outer item.
fn own(s: &mut SelectStatement, old: &[String], to: &str, item: Option<usize>) {
    for i in &mut s.items {
        match i {
            // an item is called after the row it reads
            SelectItem::Expr { expr: e, alias } if alias.is_none() => {
                let called = spg_sql::ast::figure_column_name(e);
                expr(e, old, to);
                if spg_sql::ast::figure_column_name(e) != called {
                    *alias = called;
                }
            }
            SelectItem::Expr { expr: e, .. } => expr(e, old, to),
            SelectItem::QualifiedWildcard(q) if old.contains(q) => *q = String::from(to),
            _ => {}
        }
    }
    let mut start = 0;
    let on = (s.from.iter_mut())
        .flat_map(|f| f.joins.iter_mut().enumerate())
        .filter_map(|(k, j)| {
            if j.comma {
                start = k + 1;
            }
            let sees = item.is_none_or(|n| (start..=k + 1).contains(&n));
            j.on.as_mut().filter(|_| sees)
        });
    for e in on
        .chain(&mut s.distinct_on)
        .chain(&mut s.window_check_exprs)
        .chain(&mut s.where_)
        .chain(s.group_by.iter_mut().flatten())
        .chain(&mut s.having)
        .chain(s.order_by.iter_mut().map(|o| &mut o.expr))
    {
        expr(e, old, to);
    }
    for l in s.limit.iter_mut().chain(&mut s.offset) {
        if let LimitExpr::Expr(e) = l {
            expr(e, old, to);
        }
    }
}

/// The FROM items of `s`: those after `item`, when it is one of them, and
/// one not LATERAL does not see it.
fn slots(s: &mut SelectStatement, old: &[String], to: &str, item: Option<usize>) {
    let Some(from) = &mut s.from else {
        return;
    };
    let refs =
        core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
    for (_, t) in refs
        .enumerate()
        .filter(|(m, _)| item.is_none_or(|n| *m > n))
    {
        let sees = t.lateral || item.is_none();
        let Ok(()) = t.try_for_each_slot_mut::<core::convert::Infallible>(&mut |slot| {
            match slot {
                FromSlot::Expr(e) => expr(e, old, to),
                FromSlot::Select(sub) if sees => nested(sub, old, to),
                FromSlot::Select(_) => {}
            }
            Ok(())
        });
    }
}

/// A query inside the item's, for the names no item of its own hides.
fn nested(s: &mut SelectStatement, old: &[String], to: &str) {
    let hidden = |n: &String| {
        (s.from.iter())
            .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
            .any(|t| t.alias.as_ref().unwrap_or(&t.name) == n)
    };
    let old: &Vec<String> = &old.iter().filter(|n| !hidden(n)).cloned().collect();
    if old.is_empty() {
        return;
    }
    for cte in &mut s.ctes {
        if let CteBody::Select(body) = &mut cte.body {
            nested(body, old, to);
        }
    }
    own(s, old, to, None);
    slots(s, old, to, None);
    for (_, peer) in &mut s.unions {
        nested(peer, old, to);
    }
}
