//! A FROM item written `schema.table` without an alias is named by the
//! table's bare name, as on PostgreSQL: `SELECT p.id FROM s.p`. The engine
//! names such an item by its key, so before a statement runs a qualifier
//! that is the bare name is written as the key, level by level.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CteBody, Expr, FromClause, FromSlot, LimitExpr, SelectItem, SelectStatement, Statement,
    TableRef,
};
use spg_sql::namespace::{bare_of, is_qualified};

/// One level's names: what a qualifier may say, and the key to write in
/// its place (`None`: it stays as written).
type Scope = Vec<(String, Option<String>)>;

/// The name an item is reached by; a name given twice is left alone.
fn add(scope: &mut Scope, name: String, key: Option<String>) {
    match scope.iter_mut().find(|(n, _)| *n == name) {
        Some(seen) => seen.1 = None,
        None => scope.push((name, key)),
    }
}

fn add_item(scope: &mut Scope, t: &TableRef) {
    match &t.alias {
        Some(a) => add(scope, a.clone(), None),
        None if t.names_a_relation() && is_qualified(&t.name) => {
            add(scope, String::from(bare_of(&t.name)), Some(t.name.clone()));
        }
        None => add(scope, t.name.clone(), None),
    }
}

fn add_target(scope: &mut Scope, table: &str, alias: Option<&String>) {
    match alias {
        Some(a) => add(scope, a.clone(), None),
        None if is_qualified(table) => {
            add(
                scope,
                String::from(bare_of(table)),
                Some(String::from(table)),
            );
        }
        None => add(scope, String::from(table), None),
    }
}

fn add_from(scope: &mut Scope, from: &FromClause) {
    add_item(scope, &from.primary);
    for j in &from.joins {
        add_item(scope, &j.table);
    }
}

fn rewrite(q: &mut String, scopes: &[Scope]) {
    for scope in scopes.iter().rev() {
        if let Some((_, key)) = scope.iter().find(|(n, _)| n == q) {
            if let Some(key) = key {
                q.clone_from(key);
            }
            return;
        }
    }
}

fn expr(e: &mut Expr, scopes: &[Scope]) {
    let _: Result<(), ()> = e.for_each_node_mut(
        &mut |n| {
            if let Expr::Column(c) = n
                && let Some(q) = &mut c.qualifier
            {
                rewrite(q, scopes);
            }
            Ok(())
        },
        &mut |sub| {
            select(sub, &mut scopes.to_vec());
            Ok(())
        },
    );
}

fn items(list: &mut [SelectItem], scopes: &[Scope]) {
    for it in list {
        match it {
            SelectItem::Expr { expr: e, .. } => expr(e, scopes),
            SelectItem::QualifiedWildcard(q) => rewrite(q, scopes),
            SelectItem::Wildcard => {}
        }
    }
}

fn from_slots(from: &mut FromClause, scopes: &mut Vec<Scope>) {
    let mut slots = |t: &mut TableRef, scopes: &mut Vec<Scope>| {
        let _: Result<(), ()> = t.try_for_each_slot_mut(&mut |slot| {
            match slot {
                FromSlot::Expr(e) => expr(e, scopes),
                FromSlot::Select(sub) => select(sub, scopes),
            }
            Ok(())
        });
    };
    slots(&mut from.primary, scopes);
    for j in &mut from.joins {
        slots(&mut j.table, scopes);
        if let Some(on) = &mut j.on {
            expr(on, scopes);
        }
    }
}

fn ctes(list: &mut [spg_sql::ast::Cte], scopes: &mut Vec<Scope>) {
    for cte in list {
        match &mut cte.body {
            CteBody::Select(s) => select(s, scopes),
            CteBody::Insert(i) => insert(i, scopes),
            CteBody::Update(u) => update(u, scopes),
            CteBody::Delete(d) => delete(d, scopes),
            CteBody::Merge(_) => {}
        }
    }
}

fn select(s: &mut SelectStatement, scopes: &mut Vec<Scope>) {
    ctes(&mut s.ctes, scopes);
    let mut level = Scope::new();
    if let Some(from) = &s.from {
        add_from(&mut level, from);
    }
    scopes.push(level);
    if let Some(from) = &mut s.from {
        from_slots(from, scopes);
    }
    for e in s.distinct_on.iter_mut().chain(&mut s.window_check_exprs) {
        expr(e, scopes);
    }
    items(&mut s.items, scopes);
    for e in s.where_.iter_mut().chain(&mut s.having) {
        expr(e, scopes);
    }
    for e in s.group_by.iter_mut().flatten() {
        expr(e, scopes);
    }
    for o in &mut s.order_by {
        expr(&mut o.expr, scopes);
    }
    for l in s.limit.iter_mut().chain(&mut s.offset) {
        if let LimitExpr::Expr(e) = l {
            expr(e, scopes);
        }
    }
    scopes.pop();
    for (_, peer) in &mut s.unions {
        select(peer, scopes);
    }
}

fn insert(i: &mut spg_sql::ast::InsertStatement, scopes: &mut Vec<Scope>) {
    ctes(&mut i.ctes, scopes);
    if let Some(src) = &mut i.select_source {
        select(src, scopes);
    }
}

fn update(u: &mut spg_sql::ast::UpdateStatement, scopes: &mut Vec<Scope>) {
    ctes(&mut u.ctes, scopes);
    let mut level = Scope::new();
    add_target(&mut level, &u.table, u.alias.as_ref());
    if let Some(f) = &u.from_sources {
        add_from(&mut level, &f.from);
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

fn delete(d: &mut spg_sql::ast::DeleteStatement, scopes: &mut Vec<Scope>) {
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

/// Write each bare-name qualifier of an unaliased `schema.table` item as
/// the item's key.
pub(crate) fn bind_implicit_aliases(stmt: &mut Statement) {
    let scopes = &mut Vec::new();
    match stmt {
        Statement::Select(s) => select(s, scopes),
        Statement::Insert(i) => insert(i, scopes),
        Statement::Update(u) => update(u, scopes),
        Statement::Delete(d) => delete(d, scopes),
        Statement::CreateMaterializedView(v) => select(&mut v.body, scopes),
        Statement::Explain(e) => bind_implicit_aliases(&mut e.inner),
        _ => {}
    }
}
