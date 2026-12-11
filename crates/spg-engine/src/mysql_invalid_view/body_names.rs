//! Whether a MySQL view's body names a relation or a column that is gone,
//! told from the catalog alone: nothing of the body runs, so a write
//! through a valid view calls none of its functions. What cannot be told
//! from the catalog counts as valid.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};
use spg_storage::Catalog;

/// Views deeper than this are not followed.
const MAX_DEPTH: usize = 64;

/// Whether the view keyed `key` reads, itself or through a view it reads, a
/// relation of a database the catalog has that is not there, or a column
/// its one table no longer has.
pub(super) fn invalid(cat: &Catalog, key: &str, seen: &mut Vec<String>) -> bool {
    if seen.len() >= MAX_DEPTH || seen.iter().any(|s| s == key) {
        return false;
    }
    seen.push(String::from(key));
    let Some(def) = cat.views_all().get(key) else {
        return false;
    };
    let Ok(spg_sql::ast::Statement::Select(mut body)) =
        spg_sql::parser::parse_stored_statement(&def.body)
    else {
        return false;
    };
    // the names as a read of the view resolves them, in the view's database
    crate::view_database::qualify(&mut body, key, cat, true);
    if names_missing_column(cat, &body) {
        return true;
    }
    let mut refs: Vec<(String, bool)> = Vec::new();
    crate::qualify::for_each_relation_ref(&mut body, &[], &mut |t, _| {
        refs.push((t.name.clone(), t.qualified));
    });
    refs.iter().any(
        |(name, qualified)| match relation_key(cat, name, *qualified) {
            Some(k) => cat.views_all().contains_key(&k) && invalid(cat, &k, seen),
            None => in_known_database(cat, name),
        },
    )
}

/// The stored key of the relation `name` names, when there is one.
fn relation_key(cat: &Catalog, name: &str, qualified: bool) -> Option<String> {
    if let Some(k) = crate::qualify::stored_relation_key(cat, name, qualified) {
        return Some(k);
    }
    let key = String::from(cat.in_this_database(name));
    let stored = cat.get_by_key(&key).is_some()
        || cat.views_all().contains_key(&key)
        || cat.materialized_views().contains_key(&key)
        || cat.sequences_all().contains_key(&key);
    stored.then_some(key)
}

/// Whether `name` is a table of a database this catalog holds, so that a
/// relation not found under it is gone rather than one the catalog does not
/// list.
fn in_known_database(cat: &Catalog, name: &str) -> bool {
    let Some(db) = spg_sql::namespace::database_of(name) else {
        return false;
    };
    let (schema, rel) = spg_sql::namespace::split_key(name);
    let known = cat.home_database() == Some(db) || cat.created_databases().contains(db);
    // the engine's own relations, MySQL's information_schema tables among them
    known && schema == spg_sql::namespace::PUBLIC && !rel.starts_with("__spg_")
}

/// Whether a body over exactly one table names, outside its subqueries, a
/// column that table does not have and the select list does not make.
fn names_missing_column(cat: &Catalog, body: &SelectStatement) -> bool {
    let Some(from) = &body.from else {
        return false;
    };
    let t = &from.primary;
    let plain = from.joins.is_empty()
        && body.unions.is_empty()
        && t.lateral_subquery.is_none()
        && crate::qualify::is_plain_relation_ref(t);
    if !plain {
        return false;
    }
    let Some(table) = relation_key(cat, &t.name, t.qualified).and_then(|k| cat.get_by_key(&k))
    else {
        return false;
    };
    let has = |n: &str| {
        let cols = &table.schema().columns;
        cols.iter().any(|c| c.name.eq_ignore_ascii_case(n))
    };
    let named = t
        .alias
        .as_deref()
        .unwrap_or(spg_sql::namespace::relname(&t.name));
    let mut aliases: Vec<&str> = Vec::new();
    let mut exprs: Vec<&Expr> = Vec::new();
    for item in &body.items {
        if let SelectItem::Expr { expr, alias } = item {
            exprs.push(expr);
            aliases.extend(alias.as_deref());
        }
    }
    exprs.extend(body.where_.iter().chain(&body.having));
    exprs.extend(body.group_by.iter().flatten());
    exprs.extend(body.order_by.iter().map(|o| &o.expr));
    let mut missing = false;
    for e in exprs {
        let Ok(()) = e.for_each_node::<core::convert::Infallible>(
            &mut |n| {
                if let Expr::Column(c) = n {
                    let ours = c
                        .qualifier
                        .as_deref()
                        .is_none_or(|q| q.eq_ignore_ascii_case(named));
                    let made = c.qualifier.is_none()
                        && aliases.iter().any(|a| a.eq_ignore_ascii_case(&c.name));
                    missing |= ours && !made && !has(&c.name);
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
    }
    missing
}
