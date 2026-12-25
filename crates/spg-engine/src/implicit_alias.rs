//! A FROM item `schema.table` without an alias is named by its bare name, as on
//! PostgreSQL (`SELECT p.id FROM s.p`); such a qualifier is written as the key.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CteBody, Expr, FromClause, FromSlot, LimitExpr, SelectItem, SelectStatement, Statement,
    TableRef,
};
use spg_sql::namespace::{bare_of, is_qualified};
use spg_storage::Catalog;

mod column_first;
mod dml;
mod duplicate;
mod refused;
mod same_name;
mod scalar_item;
mod scopes;
mod whole_row;
use dml::{delete, insert, merge, update};
pub(crate) use duplicate::in_text as nested_write_in_text;
pub use duplicate::is_refusal as is_duplicate_name_refusal;
pub(crate) use refused::ALIASED_REFERENCE;
use refused::INVALID_REFERENCE;
pub(crate) use refused::{first_refused, first_refused_in, refusal, refused_reference};
use same_name::add_target;
use scopes::Scopes;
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
    /// Each unaliased relation named so, as written and as the executor lists it.
    members: Vec<(String, String)>,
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
            members: Vec::new(),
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
    // a parenthesised join on the right of an outer join names its relations here
    if let Some(from) = crate::nested_joins::inner_from(t) {
        add_from(scope, from);
    }
    match &t.alias.clone() {
        Some(a) if t.names_a_relation() => add_alias(scope, a, &written(&t.name, t.qualified)),
        // a WITH query read in place keeps its name under the alias
        Some(a) if t.lateral_subquery.is_some() && t.name != *a => add_alias(scope, a, &t.name),
        Some(a) => {
            add(scope, a.clone(), None, None);
            scalar_item::note(scope, a, t);
        }
        None if t.names_a_relation() => add_target(scope, (&t.name, t.qualified), None),
        None => add(scope, t.name.clone(), None, None),
    }
}

/// A relation's name with the schema it was written with, `public` too.
fn written(name: &str, qualified: bool) -> String {
    if qualified && !is_qualified(name) {
        return alloc::format!("public{}{name}", spg_sql::namespace::SEP);
    }
    String::from(name)
}

fn add_from(scope: &mut Scope, from: &mut FromClause) {
    add_item(scope, &mut from.primary);
    for j in &mut from.joins {
        add_item(scope, &mut j.table);
    }
}

/// `p` as the key of the entry it names; `s\0p` (`s.p.id`) as that entry's name
/// when it is that relation, marked invalid when another schema's or aliased.
///
/// A release before 9.2.0 read `p` alone and refused no such name.
fn rewrite(q: &mut String, scopes: &Scopes<'_>) {
    let written = String::from(bare_of(q));
    bind_name(q, scopes);
    if crate::replay_mode::older_release() && refused_reference(q).is_some() {
        *q = written;
    }
}

fn bind_name(q: &mut String, scopes: &Scopes<'_>) {
    let schema_written = is_qualified(q);
    let name = String::from(bare_of(q));
    let Some(e) = scopes
        .levels
        .iter()
        .rev()
        .find_map(|s| s.iter().find(|e| e.name == name))
    else {
        // the table's own name, when it is in FROM under an alias
        let alias = scopes.levels.iter().rev().find_map(|s| {
            s.iter().find(|e| {
                e.aliased.as_deref().is_some_and(|r| {
                    let same = scopes.same_relation(r, q);
                    same.unwrap_or_else(|| {
                        if schema_written {
                            spg_sql::namespace::same_key(r, q)
                        } else {
                            r == name
                        }
                    })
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
        *q = same_name::pick(e, q, scopes);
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
            .is_none_or(|r| match scopes.same_relation(r, q) {
                Some(same) => !same,
                None if is_qualified(r) => r != q,
                None => !implicit,
            });
    *q = match (&e.key, invalid) {
        (_, true) => alloc::format!("{INVALID_REFERENCE}{name}"),
        (Some(key), false) => key.clone(),
        (None, false) => name,
    };
}

fn expr(e: &mut Expr, scopes: &Scopes<'_>) {
    let _: Result<(), ()> = e.for_each_node_mut(
        &mut |n| {
            if let Expr::Column(c) = n {
                match &mut c.qualifier {
                    Some(q) => rewrite(q, scopes),
                    None => {
                        scalar_item::read(c, scopes);
                        scopes.note_item_name(c);
                    }
                }
            }
            Ok(())
        },
        &mut |sub| {
            select(sub, &mut scopes.clone());
            Ok(())
        },
    );
}

fn items(list: &mut [SelectItem], scopes: &Scopes<'_>) {
    for it in list {
        match it {
            SelectItem::Expr { expr: e, .. } => expr(e, scopes),
            SelectItem::QualifiedWildcard(q) => rewrite(q, scopes),
            SelectItem::Wildcard => {}
        }
    }
}

fn from_slots(from: &mut FromClause, scopes: &mut Scopes<'_>) {
    let mut slots = |t: &mut TableRef, scopes: &mut Scopes<'_>| {
        let _: Result<(), ()> = t.try_for_each_slot_mut(&mut |slot| {
            match slot {
                FromSlot::Expr(e) => expr(e, scopes),
                FromSlot::Select(sub) => select(sub, scopes),
            }
            Ok(())
        });
    };
    slots(&mut from.primary, scopes);
    let named = |t: &TableRef| (t.alias.clone()).unwrap_or_else(|| String::from(bare_of(&t.name)));
    let names: Vec<String> = match from.joins.len() {
        0 | 1 => Vec::new(),
        _ => core::iter::once(&from.primary)
            .chain(from.joins.iter().map(|j| &j.table))
            .map(named)
            .collect(),
    };
    let mut start = 0;
    for (n, j) in from.joins.iter_mut().enumerate() {
        slots(&mut j.table, scopes);
        if j.comma {
            start = n + 1;
        }
        if let Some(on) = &mut j.on {
            expr(on, scopes);
            if let Some(later) = names.get(n + 2..) {
                scopes.note_unseen_reads(on, [&names[..start], later]);
            }
        }
    }
}

/// Binds each WITH query, then leaves their names in scope for the rest of
/// the statement; the caller truncates `scopes.ctes` when it is done.
fn ctes(list: &mut [spg_sql::ast::Cte], scopes: &mut Scopes<'_>) {
    // under RECURSIVE every query of the clause sees every name
    if list.iter().any(|c| c.recursive) {
        scopes.ctes.extend(list.iter().map(|c| c.name.clone()));
    }
    for cte in list {
        let name = cte.name.clone();
        match &mut cte.body {
            CteBody::Select(s) => select(s, scopes),
            CteBody::Insert(i) => insert(i, scopes),
            CteBody::Update(u) => update(u, scopes),
            CteBody::Delete(d) => delete(d, scopes),
            CteBody::Merge(m) => merge(m, scopes),
        }
        if !cte.recursive {
            scopes.ctes.push(name);
        }
    }
}

fn select(s: &mut SelectStatement, scopes: &mut Scopes<'_>) {
    let with = scopes.ctes.len();
    ctes(&mut s.ctes, scopes);
    let mut level = Scope::new();
    if let Some(from) = &mut s.from {
        same_name::qualify_shared(scopes, same_name::relation_names(from));
        add_from(&mut level, from);
    }
    scopes.levels.push(level);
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
    scopes.levels.pop();
    for (_, peer) in &mut s.unions {
        select(peer, scopes);
    }
    scopes.ctes.truncate(with);
}

/// [`bind_implicit_aliases`] for a MERGE, which a routine's body runs without it.
pub(crate) fn bind_merge(cat: &Catalog, m: &mut spg_sql::ast::MergeStatement) {
    let levels = Vec::new();
    let item_named = &core::cell::Cell::new(false);
    merge(
        m,
        &mut Scopes {
            levels,
            cat,
            item_named,
            ctes: Vec::new(),
            path_bound: &core::cell::Cell::new(false),
        },
    );
}

/// Write each bare-name qualifier of an unaliased `schema.table` item as its key.
///
/// Returns whether the binding read the search path (see `Scopes::path_bound`):
/// the statement then holds this path and may not be cached.
pub(crate) fn bind_implicit_aliases(cat: &Catalog, mysql: bool, stmt: &mut Statement) -> bool {
    let item_named = core::cell::Cell::new(false);
    let path_bound = core::cell::Cell::new(false);
    let scopes = &mut Scopes {
        levels: Vec::new(),
        cat,
        item_named: &item_named,
        ctes: Vec::new(),
        path_bound: &path_bound,
    };
    match stmt {
        Statement::Select(s) => select(s, scopes),
        Statement::Insert(i) => insert(i, scopes),
        Statement::Update(u) => update(u, scopes),
        Statement::Delete(d) => delete(d, scopes),
        Statement::Merge(m) => merge(m, scopes),
        Statement::CreateMaterializedView(v) => select(&mut v.body, scopes),
        Statement::Explain(e) => path_bound.set(bind_implicit_aliases(cat, mysql, &mut e.inner)),
        Statement::DeclareCursor { query, .. } => {
            path_bound.set(bind_implicit_aliases(cat, mysql, query));
        }
        _ => {}
    }
    if item_named.get() && !crate::replay_mode::older_release() {
        column_first::bind(cat, mysql, stmt);
    }
    path_bound.get()
}
