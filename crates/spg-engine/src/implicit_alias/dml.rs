//! The names an INSERT's, UPDATE's and DELETE's own levels reach.

use alloc::vec::Vec;

use super::{Scope, add_from, add_target, ctes, expr, from_slots, items, select};

pub(super) fn insert(i: &mut spg_sql::ast::InsertStatement, scopes: &mut Vec<Scope>) {
    ctes(&mut i.ctes, scopes);
    if let Some(src) = &mut i.select_source {
        select(src, scopes);
    }
}

pub(super) fn update(u: &mut spg_sql::ast::UpdateStatement, scopes: &mut Vec<Scope>) {
    ctes(&mut u.ctes, scopes);
    let mut level = Scope::new();
    add_target(&mut level, &u.table, u.alias.as_ref());
    if let Some(f) = &mut u.from_sources {
        add_from(&mut level, &mut f.from);
    }
    scopes.push(level);
    if let Some(f) = &mut u.from_sources {
        from_slots(&mut f.from, scopes);
        if let Some(w) = &mut f.sub_where {
            expr(w, scopes);
        }
    }
    for (_, e) in &mut u.assignments {
        expr(e, scopes);
    }
    if let Some(w) = &mut u.where_ {
        expr(w, scopes);
    }
    if let Some(r) = &mut u.returning {
        items(r, scopes);
    }
    scopes.pop();
}

pub(super) fn delete(d: &mut spg_sql::ast::DeleteStatement, scopes: &mut Vec<Scope>) {
    ctes(&mut d.ctes, scopes);
    let mut level = Scope::new();
    add_target(&mut level, &d.table, d.alias.as_ref());
    scopes.push(level);
    if let Some(w) = &mut d.where_ {
        expr(w, scopes);
    }
    if let Some(r) = &mut d.returning {
        items(r, scopes);
    }
    scopes.pop();
}
