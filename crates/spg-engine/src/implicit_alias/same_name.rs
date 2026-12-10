//! Two relations of one level that share a bare name (`FROM s2.t, public.t`):
//! a bare `t.v` is ambiguous, and `s2.t.v` or `public.t.v` reads its own, as in
//! PostgreSQL 18.6.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::FromClause;
use spg_sql::namespace::{bare_of, is_qualified, qualified_key};

use super::refused::{AMBIGUOUS_REFERENCE, INVALID_REFERENCE};
use super::{Entry, Scope, Scopes, add, add_alias, written};

/// The unaliased relation items of `from`, by name and whether the schema is written.
pub(super) fn relation_names(from: &mut FromClause) -> Vec<(&mut String, &mut bool)> {
    let items =
        core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
    items
        .filter(|t| t.alias.is_none() && t.names_a_relation())
        .map(|t| (&mut t.name, &mut t.qualified))
        .collect()
}

/// Each item the search path reaches in a schema other than `public`, written
/// with that schema when another item of its level has its bare name: the
/// executor tells the two apart by the name each is written with. A name a
/// WITH query in scope has is that query's, not a table's.
pub(super) fn qualify_shared(scopes: &Scopes<'_>, names: Vec<(&mut String, &mut bool)>) {
    let cat = scopes.cat;
    let bare: Vec<String> = names
        .iter()
        .map(|(n, _)| String::from(bare_of(n)))
        .collect();
    for (i, (name, qualified)) in names.into_iter().enumerate() {
        let shared = (bare.iter().enumerate()).any(|(j, b)| j != i && *b == bare[i]);
        if !shared || *qualified || is_qualified(name) || scopes.ctes.contains(name) {
            continue;
        }
        let Some(reached) = cat.get_written(name, false) else {
            continue;
        };
        let key = (cat.effective_search_path().iter())
            .map(|s| qualified_key(s, name))
            .find(|k| {
                cat.get_written(k, true)
                    .is_some_and(|t| core::ptr::eq(t, reached))
            });
        if let Some(key) = key.filter(|k| is_qualified(k)) {
            *name = key;
            *qualified = true;
            scopes.path_bound.set(true);
        }
    }
}

/// The name an unaliased relation or DML target is reached by; the
/// executor lists it as `table`, which a schema-written qualifier picks.
pub(super) fn add_target(
    scope: &mut Scope,
    (table, qualified): (&str, bool),
    alias: Option<&String>,
) {
    let relation = written(table, qualified);
    let name = match alias {
        Some(a) => return add_alias(scope, a, &relation),
        None if is_qualified(table) => {
            let name = String::from(bare_of(table));
            add(
                scope,
                name.clone(),
                Some(relation.clone()),
                Some(relation.clone()),
            );
            name
        }
        // a temporary relation a view body stores by its session name is read by its own
        None => match spg_storage::shown_relname(table) {
            shown if shown != table => {
                let name = String::from(shown);
                add(
                    scope,
                    name.clone(),
                    Some(relation.clone()),
                    Some(relation.clone()),
                );
                name
            }
            _ => {
                add(scope, String::from(table), None, Some(relation.clone()));
                String::from(table)
            }
        },
    };
    if let Some(e) = scope.iter_mut().find(|e| e.name == name) {
        e.members.push((relation, String::from(table)));
    }
}

/// The qualifier for `q`, which names entry `e` that two items share: a
/// schema written with it picks the one relation it names.
pub(super) fn pick(e: &Entry, q: &str, scopes: &Scopes<'_>) -> String {
    let name = bare_of(q);
    if !is_qualified(q) || e.members.len() < 2 {
        return alloc::format!("{AMBIGUOUS_REFERENCE}{name}");
    }
    let same = |r: &String| scopes.same_relation(r, q).unwrap_or_else(|| r == q);
    let mut hits = (e.members.iter()).filter(|(r, _)| same(r));
    match (hits.next(), hits.next()) {
        (Some((_, label)), None) => label.clone(),
        (None, _) => alloc::format!("{INVALID_REFERENCE}{name}"),
        _ => alloc::format!("{AMBIGUOUS_REFERENCE}{name}"),
    }
}
