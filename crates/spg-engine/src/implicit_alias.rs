//! A FROM item `schema.table` without an alias is named by its bare name, as on
//! PostgreSQL (`SELECT p.id FROM s.p`); such a qualifier is written as the key.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CteBody, Expr, FromClause, FromSlot, LimitExpr, SelectItem, SelectStatement, Statement,
    TableRef,
};
use spg_sql::namespace::{bare_of, is_qualified};

mod refused;
mod scalar_item;
mod whole_row;
use refused::{ALIASED_REFERENCE, AMBIGUOUS_REFERENCE, INVALID_REFERENCE};
pub(crate) use refused::{first_refused, refused_reference};
pub(crate) use whole_row::whole_row_item;

/// A name a level's FROM item is reached by.
#[derive(Clone)]
struct Entry {
    name: String,
    /// The key to write in its place (`None`: it stays as written).
    key: Option<String>,
    /// The relation as written, for a relation item without an alias.
    relation: Option<String>,
    /// The relation an alias stands for.
    aliased: Option<String>,
    /// The one column of a function item, which its name alone also reads.
    scalar_column: Option<String>,
    ambiguous: bool,
}

type Scope = Vec<Entry>;

/// The name an item is reached by; given twice, ambiguous if either is implicit.
fn add(scope: &mut Scope, name: String, key: Option<String>, relation: Option<String>) {
    match scope.iter_mut().find(|e| e.name == name) {
        Some(seen) => {
            seen.ambiguous |= seen.key.is_some() || key.is_some();
            seen.key = None;
        }
        None => scope.push(Entry {
            name,
            key,
            relation,
            aliased: None,
            scalar_column: None,
            ambiguous: false,
        }),
    }
}

/// An alias, remembering the relation it stands for.
fn add_alias(scope: &mut Scope, alias: &str, relation: &str) {
    add(scope, String::from(alias), None, None);
    if let Some(e) = scope.iter_mut().find(|e| e.name == alias) {
        e.aliased = Some(String::from(relation));
    }
}

fn add_item(scope: &mut Scope, t: &mut TableRef) {
    match &t.alias.clone() {
        Some(a) if t.names_a_relation() => add_alias(scope, a, &t.name),
        Some(a) => {
            add(scope, a.clone(), None, None);
            scalar_item::note(scope, a, t);
        }
        None if t.names_a_relation() => add_target(scope, &t.name, None),
        None => add(scope, t.name.clone(), None, None),
    }
}

fn add_target(scope: &mut Scope, table: &str, alias: Option<&String>) {
    let relation = Some(String::from(table));
    match alias {
        Some(a) => add_alias(scope, a, table),
        None if is_qualified(table) => {
            add(
                scope,
                String::from(bare_of(table)),
                relation.clone(),
                relation,
            );
        }
        None => add(scope, String::from(table), None, relation),
    }
}

fn add_from(scope: &mut Scope, from: &mut FromClause) {
    add_item(scope, &mut from.primary);
    for j in &mut from.joins {
        add_item(scope, &mut j.table);
    }
}

/// `p` as the key of the entry it names; `s\0p` (`s.p.id`) as that entry's name
/// when it is that relation, marked invalid when another schema's or aliased.
fn rewrite(q: &mut String, scopes: &[Scope]) {
    let schema_written = is_qualified(q);
    let name = String::from(bare_of(q));
    let Some(e) = scopes
        .iter()
        .rev()
        .find_map(|s| s.iter().find(|e| e.name == name))
    else {
        // the table's own name, when it is in FROM under an alias
        let alias = scopes.iter().rev().find_map(|s| {
            s.iter().find(|e| {
                e.aliased.as_deref().is_some_and(|r| {
                    if schema_written {
                        spg_sql::namespace::same_key(r, q)
                    } else {
                        r == name
                    }
                })
            })
        });
        *q = match alias {
            Some(e) => alloc::format!("{ALIASED_REFERENCE}{name}{ALIASED_REFERENCE}{}", e.name),
            None => name,
        };
        return;
    };
    if e.ambiguous {
        *q = alloc::format!("{AMBIGUOUS_REFERENCE}{name}");
        return;
    }
    // `s.lj` cannot name an implicit schema's key; a catalog relation's is its alias
    let implicit = spg_sql::namespace::qualifier_is_implicit(spg_sql::namespace::schema_of(q));
    let catalog = e
        .aliased
        .as_deref()
        .is_some_and(|r| r.starts_with("__spg_"));
    let invalid = schema_written
        && !(implicit && catalog)
        && e.relation
            .as_ref()
            .is_none_or(|r| if is_qualified(r) { r != q } else { !implicit });
    *q = match (&e.key, invalid) {
        (_, true) => alloc::format!("{INVALID_REFERENCE}{name}"),
        (Some(key), false) => key.clone(),
        (None, false) => name,
    };
}

fn expr(e: &mut Expr, scopes: &[Scope]) {
    let _: Result<(), ()> = e.for_each_node_mut(
        &mut |n| {
            if let Expr::Column(c) = n {
                match &mut c.qualifier {
                    Some(q) => rewrite(q, scopes),
                    None => scalar_item::read(c, scopes),
                }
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
    if let Some(from) = &mut s.from {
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

/// Write each bare-name qualifier of an unaliased `schema.table` item as its key.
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
