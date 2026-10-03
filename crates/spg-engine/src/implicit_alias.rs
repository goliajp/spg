//! A FROM item written `schema.table` without an alias is named by its table's
//! bare name, as on PostgreSQL (`SELECT p.id FROM s.p`). The engine names it by
//! its key, so before a statement runs such a qualifier is written as the key.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CteBody, Expr, FromClause, FromSlot, LimitExpr, SelectItem, SelectStatement, Statement,
    TableRef,
};
use spg_sql::namespace::{bare_of, is_qualified};
use spg_storage::ColumnSchema;

/// A qualifier the statement may not use, marked with why: an entry named by
/// a schema it is not in, and a bare name two entries share.
pub(crate) const INVALID_REFERENCE: char = '\u{1}';
pub(crate) const AMBIGUOUS_REFERENCE: char = '\u{2}';

/// A name a level's FROM item is reached by.
#[derive(Clone)]
struct Entry {
    name: String,
    /// The key to write in its place (`None`: it stays as written).
    key: Option<String>,
    /// The relation as written, for a relation item without an alias.
    relation: Option<String>,
    ambiguous: bool,
}

type Scope = Vec<Entry>;

/// The name an item is reached by. A name given twice is left alone unless
/// one of the two is a table's implicit name, which makes it ambiguous.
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
            ambiguous: false,
        }),
    }
}

fn add_item(scope: &mut Scope, t: &TableRef) {
    match &t.alias {
        Some(a) => add(scope, a.clone(), None, None),
        None if t.names_a_relation() => add_target(scope, &t.name, None),
        None => add(scope, t.name.clone(), None, None),
    }
}

fn add_target(scope: &mut Scope, table: &str, alias: Option<&String>) {
    let relation = Some(String::from(table));
    match alias {
        Some(a) => add(scope, a.clone(), None, None),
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

fn add_from(scope: &mut Scope, from: &FromClause) {
    add_item(scope, &from.primary);
    for j in &from.joins {
        add_item(scope, &j.table);
    }
}

/// `p` as the key of the entry it names; `s\0p` (`s.p.id`) as that entry's name
/// when it is that relation, marked invalid when another schema's or aliased.
fn rewrite(q: &mut String, scopes: &[Scope]) {
    let schema_written = is_qualified(q);
    let name = if schema_written {
        String::from(bare_of(q))
    } else {
        q.clone()
    };
    let Some(e) = scopes
        .iter()
        .rev()
        .find_map(|s| s.iter().find(|e| e.name == name))
    else {
        if schema_written {
            *q = name;
        }
        return;
    };
    if e.ambiguous {
        *q = alloc::format!("{AMBIGUOUS_REFERENCE}{name}");
        return;
    }
    let invalid = schema_written
        && e.relation
            .as_ref()
            .is_none_or(|r| is_qualified(r) && r != q);
    *q = match (&e.key, invalid) {
        (_, true) => alloc::format!("{INVALID_REFERENCE}{name}"),
        (Some(key), false) => key.clone(),
        (None, false) => name,
    };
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

/// The FROM item a bare name refers to as a whole row: one named so, or an
/// unaliased `schema.table`. A single item is the scan's alias; a join
/// qualifies each column with its item's name.
pub(crate) fn whole_row_item<'a>(
    alias: Option<&'a str>,
    columns: &'a [ColumnSchema],
    name: &str,
) -> Option<&'a str> {
    let named = |item: &str| item == name || (is_qualified(item) && bare_of(item) == name);
    if let Some(alias) = alias.filter(|a| named(a)) {
        return Some(alias);
    }
    columns
        .iter()
        .filter_map(|s| s.name.rsplit_once('.').map(|(item, _)| item))
        .find(|item| named(item))
}

/// The sentence for a qualifier `rewrite` marked as refused.
pub(crate) fn refused_reference(q: &str) -> Option<String> {
    if let Some(t) = q.strip_prefix(INVALID_REFERENCE) {
        return Some(alloc::format!(
            "invalid reference to FROM-clause entry for table \"{t}\" DETAIL: There is an entry \
             for table \"{t}\", but it cannot be referenced from this part of the query."
        ));
    }
    let t = q.strip_prefix(AMBIGUOUS_REFERENCE)?;
    Some(alloc::format!("table reference \"{t}\" is ambiguous"))
}
