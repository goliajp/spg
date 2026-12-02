//! The names an INSERT's, UPDATE's and DELETE's own levels reach.

use spg_sql::ast::OnConflictAction;

use super::{Scope, Scopes, add_from, add_target, ctes, expr, from_slots, items, select};

pub(super) fn insert(i: &mut spg_sql::ast::InsertStatement, scopes: &mut Scopes<'_>) {
    ctes(&mut i.ctes, scopes);
    if let Some(src) = &mut i.select_source {
        select(src, scopes);
    }
    let mut level = Scope::new();
    add_target(&mut level, (&i.table, i.table_qualified), i.alias.as_ref());
    scopes.levels.push(level);
    if let Some(r) = &mut i.returning {
        items(r, scopes);
    }
    if let Some(oc) = &mut i.on_conflict
        && let OnConflictAction::Update {
            assignments,
            where_,
        } = &mut oc.action
    {
        for e in assignments.iter_mut().map(|(_, e)| e).chain(where_) {
            expr(e, scopes);
        }
    }
    scopes.levels.pop();
}

pub(super) fn update(u: &mut spg_sql::ast::UpdateStatement, scopes: &mut Scopes<'_>) {
    ctes(&mut u.ctes, scopes);
    let mut level = Scope::new();
    add_target(&mut level, (&u.table, u.table_qualified), u.alias.as_ref());
    if let Some(f) = &mut u.from_sources {
        add_from(&mut level, &mut f.from);
    }
    scopes.levels.push(level);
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
    scopes.levels.pop();
}

pub(super) fn delete(d: &mut spg_sql::ast::DeleteStatement, scopes: &mut Scopes<'_>) {
    ctes(&mut d.ctes, scopes);
    let mut level = Scope::new();
    add_target(&mut level, (&d.table, d.table_qualified), d.alias.as_ref());
    scopes.levels.push(level);
    if let Some(w) = &mut d.where_ {
        expr(w, scopes);
    }
    if let Some(r) = &mut d.returning {
        items(r, scopes);
    }
    scopes.levels.pop();
}
