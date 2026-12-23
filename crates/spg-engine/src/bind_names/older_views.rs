//! A write a release before 9.2.0 logged by a bare name. That release looked
//! the name up among `public`'s views before anything else, whatever the
//! search path, and a view's own base by its bare name; its log replays so.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Cte, CteBody, InsertStatement, MergeStatement, Statement, TableRef};
use spg_sql::namespace::{PUBLIC, SEP, is_qualified, qualified_key};
use spg_storage::{Catalog, Table};

/// The bare write targets of an older statement that are views of `public`
/// behind another relation of the name, spelled as that view and still read
/// by their own names.
pub(super) fn targets(cat: &Catalog, stmt: &mut Statement) {
    if !crate::replay_mode::older_release() {
        return;
    }
    match stmt {
        Statement::Insert(i) => {
            spell(cat, &mut i.table, i.table_qualified, &mut i.alias);
            ctes(cat, &mut i.ctes);
        }
        Statement::Update(u) => {
            spell(cat, &mut u.table, u.table_qualified, &mut u.alias);
            ctes(cat, &mut u.ctes);
        }
        Statement::Delete(d) => {
            spell(cat, &mut d.table, d.table_qualified, &mut d.alias);
            ctes(cat, &mut d.ctes);
        }
        Statement::Merge(m) => merge(cat, m),
        Statement::Select(s) => ctes(cat, &mut s.ctes),
        // a prepared body is bound at each EXECUTE
        _ => {}
    }
}

fn ctes(cat: &Catalog, ctes: &mut Vec<Cte>) {
    for cte in ctes {
        match &mut cte.body {
            CteBody::Insert(i) => spell(cat, &mut i.table, i.table_qualified, &mut i.alias),
            CteBody::Update(u) => spell(cat, &mut u.table, u.table_qualified, &mut u.alias),
            CteBody::Delete(d) => spell(cat, &mut d.table, d.table_qualified, &mut d.alias),
            CteBody::Merge(m) => merge(cat, m),
            CteBody::Select(_) => {}
        }
    }
}

fn merge(cat: &Catalog, m: &mut MergeStatement) {
    ctes(cat, &mut m.ctes);
    spell(cat, &mut m.target, false, &mut m.target_alias);
}

fn spell(cat: &Catalog, table: &mut String, qualified: bool, alias: &mut Option<String>) {
    if qualified || is_qualified(table) || !public_view(cat, table) {
        return;
    }
    // only where the path leads to a namesake, which the write would change
    // instead; a name it does not hold stays refused as missing
    let public = cat.in_this_database(table);
    if cat.path_key(table).is_none_or(|key| key == public) {
        return;
    }
    let exact = in_public(table);
    let bare = core::mem::replace(table, exact);
    alias.get_or_insert(bare);
}

fn public_view(cat: &Catalog, name: &str) -> bool {
    cat.views_all()
        .contains_key(cat.in_this_database(name).as_ref())
}

fn in_public(name: &str) -> String {
    alloc::format!("{SEP}{PUBLIC}{SEP}{name}")
}

/// The table an older release found for a name: along the search path past
/// views and sequences, which this one stops at, then `public`'s.
fn older_table<'c>(cat: &'c Catalog, name: &str) -> Option<&'c Table> {
    let found = cat.get(name);
    if found.is_some_and(|t| cat.path_key(name).as_ref() == Some(&t.schema().name)) {
        return found;
    }
    let path = cat.effective_search_path();
    path.iter()
        .find_map(|schema| {
            let key = qualified_key(schema, name);
            cat.get_by_key(cat.in_this_database(&key).as_ref())
        })
        .or(found)
}

/// Which relation of a name an older release took for a view's base when
/// both a table and a view of `public` have it.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum BaseOrder {
    /// INSERT … VALUES and MERGE wrote the table.
    TableFirst,
    /// UPDATE and DELETE ran again on the base's bare name: the view.
    ViewFirst,
    /// INSERT … SELECT ran again once, as INSERT … VALUES.
    ViewFirstOnce,
    /// The lookup of any other name, which a MySQL session's statement keeps.
    AsRead,
}

impl crate::Engine {
    /// `older`, unless a MySQL session runs the statement.
    pub(crate) fn base_order(&self, older: BaseOrder) -> BaseOrder {
        if self.sess().speaks_mysql {
            BaseOrder::AsRead
        } else {
            older
        }
    }
}

impl BaseOrder {
    pub(crate) fn of_insert(i: &InsertStatement) -> Self {
        if i.select_source.is_some() {
            Self::ViewFirstOnce
        } else {
            Self::TableFirst
        }
    }
}

/// The relation a view's body names, as a write through the view reaches it,
/// and the order for that relation's own body.
pub(crate) fn view_base(cat: &Catalog, read: &TableRef, order: BaseOrder) -> (String, BaseOrder) {
    if crate::replay_mode::older_release() && order != BaseOrder::AsRead {
        let view = !is_qualified(&read.name) && public_view(cat, &read.name);
        match (order, view, older_table(cat, &read.name)) {
            (BaseOrder::ViewFirst, true, _) => return (in_public(&read.name), order),
            (BaseOrder::ViewFirstOnce, true, Some(_)) => {
                return (in_public(&read.name), BaseOrder::TableFirst);
            }
            (_, _, Some(table)) => {
                let key = table.schema().name.clone();
                let reached =
                    is_qualified(&key) || cat.path_key(&read.name).as_deref() == Some(key.as_str());
                return (if reached { key } else { in_public(&key) }, order);
            }
            (_, true, None) => return (in_public(&read.name), order),
            _ => {}
        }
    }
    let base = super::written_key(cat, read.name.clone(), read.qualified);
    (base, order)
}
