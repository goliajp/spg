//! Copies of a select-list or grouping expression can share the places of
//! their wide literals. Equality of the marked expressions lets grouping
//! and DISTINCT recognize the copies.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};
use spg_storage::Catalog;

use super::hex_truths::note_of;
use crate::EngineError;
use crate::expr_analysis::rewrite_nodes_mut;
use crate::substitute::walk_select_exprs_mut;

type Seen = (Expr, Vec<String>);

pub(super) fn share(s: &mut SelectStatement, cat: &Catalog) {
    let grouped = if let Some(group_by) = &mut s.group_by {
        let seen = noted(select_exprs(&s.items));
        for e in &mut *group_by {
            adopt(e, &seen);
        }
        noted(group_by.iter())
    } else {
        Vec::new()
    };
    if !grouped.is_empty() {
        for item in &mut s.items {
            if let SelectItem::Expr { expr, .. } = item {
                adopt(expr, &grouped);
            }
        }
    }
    if s.order_by.is_empty() {
        return;
    }
    let joined = crate::orderby::mysql_distinct::join_order_matches(s, cat, |expr| {
        with_places(expr).map(|(bare, _)| bare)
    });
    let projected: Vec<_> = if joined.is_none() {
        select_exprs(&s.items).filter_map(with_places).collect()
    } else {
        Vec::new()
    };
    for (index, order) in s.order_by.iter_mut().enumerate() {
        // MySQL reads a select item repeated inside a larger sort expression separately
        let from = if let Some(joined) = &joined {
            joined[index].and_then(|item| match &s.items[item] {
                SelectItem::Expr { expr, .. } => with_places(expr).map(|(_, places)| places),
                _ => None,
            })
        } else {
            with_places(&order.expr).and_then(|(bare, _)| {
                projected
                    .iter()
                    .find(|(expr, _)| *expr == bare)
                    .map(|(_, places)| places.clone())
            })
        };
        if let Some(from) = from {
            install(&mut order.expr, &from);
        } else {
            adopt(&mut order.expr, &grouped);
        }
    }
}

fn select_exprs(items: &[SelectItem]) -> impl Iterator<Item = &Expr> {
    items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    })
}

fn noted<'a>(exprs: impl Iterator<Item = &'a Expr>) -> Vec<Seen> {
    let mut seen = Vec::new();
    for e in exprs {
        walk_block(&mut e.clone(), &mut |n| {
            seen.extend(with_places(n));
            false
        });
    }
    seen
}

fn adopt(e: &mut Expr, seen: &[Seen]) {
    if seen.is_empty() {
        return;
    }
    walk_block(e, &mut |n| {
        let Some((bare, _)) = with_places(n) else {
            return true;
        };
        let Some((_, from)) = seen.iter().find(|(expr, _)| *expr == bare) else {
            return false;
        };
        install(n, from);
        true
    });
}

fn with_places(e: &Expr) -> Option<Seen> {
    let mut bare = e.clone();
    let places = RefCell::new(Vec::new());
    walk_notes(&mut bare, &|note| {
        places.borrow_mut().push(note.clone());
        let at = note.rfind(':').map_or(note.len(), |i| i + 1);
        note.truncate(at);
    });
    let places = places.into_inner();
    (!places.is_empty()).then_some((bare, places))
}

fn install(e: &mut Expr, places: &[String]) {
    let places = RefCell::new(places.iter());
    walk_notes(e, &|note| {
        if let Some(place) = places.borrow_mut().next() {
            note.clone_from(place);
        }
    });
}

/// Corresponding literals in equal trees pair in the order of this walk.
fn walk_notes(e: &mut Expr, visit: &impl Fn(&mut String)) {
    let _ = e.for_each_node_mut::<EngineError>(
        &mut |n| {
            if let Some(note) = note_of(n) {
                visit(note);
            }
            Ok(())
        },
        &mut |s| {
            walk_select_exprs_mut(s, &mut |e| {
                walk_notes(e, visit);
                Ok(())
            })
        },
    );
}

/// A subquery's operands belong to this block. Its body has its own copies.
fn walk_block(e: &mut Expr, visit: &mut impl FnMut(&mut Expr) -> bool) {
    rewrite_nodes_mut(e, &mut |n| {
        if visit(n) {
            return true;
        }
        match n {
            Expr::InSubquery { expr, .. } => walk_block(expr, visit),
            Expr::RowInSubquery { row, .. } | Expr::RowCmpSubquery { row, .. } => {
                for e in row {
                    walk_block(e, visit);
                }
            }
            _ => {}
        }
        false
    });
}
