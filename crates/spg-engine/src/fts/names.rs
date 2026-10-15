//! The text search configurations `CREATE TEXT SEARCH CONFIGURATION` made
//! that a statement can name, set for its thread the way
//! `collate::names` is: a configuration is named by text when the
//! expression runs (a query's, or one an index or view keeps).

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use super::config::{TsMap, split_name};
use super::{TsConfig, TsDict};

#[cfg(feature = "std")]
extern crate std;

/// Each configuration by `(schema, name)`, the bare names `pg_catalog`
/// and then the search path show (a built-in one of the same name comes
/// first), and the built-in ones a superuser took over or dropped.
#[derive(Default)]
pub(crate) struct Names {
    pub qualified: Vec<(String, String, Arc<TsMap>)>,
    pub visible: Vec<(String, Arc<TsMap>)>,
    pub hidden: Vec<&'static str>,
    /// The dictionaries made here, the same way, and each one's name as
    /// the search path shows it, by oid.
    pub dicts: Vec<(String, String, TsDict)>,
    pub visible_dicts: Vec<(String, TsDict)>,
    pub dict_names: Vec<(u32, String)>,
}

#[cfg(feature = "std")]
std::thread_local! {
    static NAMES: core::cell::RefCell<Names> = core::cell::RefCell::new(Names::default());
}

#[cfg(feature = "std")]
pub(crate) fn install(names: Names) {
    NAMES.with(|n| *n.borrow_mut() = names);
}

#[cfg(not(feature = "std"))]
pub(crate) fn install(_names: Names) {}

/// The configuration `name` names: `pg_catalog`'s first, then the
/// search path's, or `schema.name`.
pub fn resolve(name: &str) -> Option<TsConfig> {
    let (schema, bare) = split_name(name)?;
    if schema.as_deref().is_none_or(|s| s == "pg_catalog")
        && let Some(builtin) = TsConfig::builtin(&bare).filter(|_| !hidden(&bare))
    {
        return Some(builtin);
    }
    user(schema.as_deref(), &bare).map(TsConfig::Mapped)
}

/// The dictionary `name` names: a built-in one first, then the search
/// path's, or `schema.name`.
pub fn dictionary(name: &str) -> Option<TsDict> {
    if let Some(d) = TsDict::from_name(name) {
        return Some(d);
    }
    let (schema, bare) = split_name(name)?;
    user_dictionary(schema.as_deref(), &bare)
}

#[cfg(feature = "std")]
fn user_dictionary(schema: Option<&str>, bare: &str) -> Option<TsDict> {
    NAMES.with(|n| {
        let n = n.borrow();
        match schema {
            Some(s) => n
                .dicts
                .iter()
                .find(|(qs, qb, _)| qs == s && qb == bare)
                .map(|e| e.2),
            None => n.visible_dicts.iter().find(|(b, _)| b == bare).map(|e| e.1),
        }
    })
}

#[cfg(not(feature = "std"))]
fn user_dictionary(_schema: Option<&str>, _bare: &str) -> Option<TsDict> {
    None
}

/// A dictionary made here by its oid, named as the search path shows it.
#[cfg(feature = "std")]
pub fn dictionary_name(oid: u32) -> Option<String> {
    NAMES.with(|n| {
        let n = n.borrow();
        n.dict_names
            .iter()
            .find(|(o, _)| *o == oid)
            .map(|e| e.1.clone())
    })
}

#[cfg(not(feature = "std"))]
pub fn dictionary_name(_oid: u32) -> Option<String> {
    None
}

#[cfg(feature = "std")]
fn user(schema: Option<&str>, bare: &str) -> Option<Arc<TsMap>> {
    NAMES.with(|n| {
        let n = n.borrow();
        match schema {
            Some(s) => n
                .qualified
                .iter()
                .find(|(qs, qb, _)| qs == s && qb == bare)
                .map(|e| Arc::clone(&e.2)),
            None => n
                .visible
                .iter()
                .find(|(b, _)| b == bare)
                .map(|e| Arc::clone(&e.1)),
        }
    })
}

/// The configuration a constant `text` names under this statement's search
/// path, written qualified when it is one made here; `None` when it is
/// qualified already, a built-in one, or names nothing.
#[cfg(feature = "std")]
pub(crate) fn qualified_on_path(text: &str) -> Option<String> {
    let (None, bare) = split_name(text)? else {
        return None;
    };
    if TsConfig::builtin(&bare).is_some() && !hidden(&bare) {
        return None;
    }
    NAMES.with(|n| {
        let n = n.borrow();
        let (_, map) = n.visible.iter().find(|(b, _)| *b == bare)?;
        let (schema, ..) = n
            .qualified
            .iter()
            .find(|(_, qb, m)| *qb == bare && Arc::ptr_eq(m, map))?;
        let q = crate::eval::strings::pg_quote_ident;
        Some(alloc::format!("{}.{}", q(schema), q(&bare)))
    })
}

#[cfg(not(feature = "std"))]
pub(crate) fn qualified_on_path(_text: &str) -> Option<String> {
    None
}

#[cfg(feature = "std")]
fn hidden(bare: &str) -> bool {
    NAMES.with(|n| n.borrow().hidden.contains(&bare))
}

#[cfg(not(feature = "std"))]
fn hidden(_bare: &str) -> bool {
    false
}

#[cfg(not(feature = "std"))]
fn user(_schema: Option<&str>, _bare: &str) -> Option<Arc<TsMap>> {
    None
}
