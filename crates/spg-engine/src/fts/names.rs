//! The text search configurations `CREATE TEXT SEARCH CONFIGURATION` made
//! that a statement can name, set for its thread the way
//! `collate::names` is: a configuration is named by text when the
//! expression runs (a query's, or one an index or view keeps).

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use super::TsConfig;
use super::config::{TsMap, split_name};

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
