//! The tables and views a MySQL session's DROP names: all looked up before
//! any goes, and every one that is not there told in one error, or in a note
//! each under IF EXISTS.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{database_of, split_key};
use spg_storage::Catalog;

use crate::{Engine, EngineError};

/// What a MySQL DROP is of.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Dropped {
    Table,
    /// `DROP TEMPORARY TABLE`, which sees no other table.
    Temporary,
    View,
}

impl Engine {
    /// The keys of `names`, those that are there.
    pub(crate) fn mysql_dropped(
        &mut self,
        names: &[String],
        what: Dropped,
        if_exists: bool,
    ) -> Result<Vec<String>, EngineError> {
        let cat = self.active_catalog();
        let database = self.session_param("spg.database").unwrap_or("spg");
        let mut keys = Vec::new();
        let mut notes = Vec::new();
        let mut unknown = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let bare = split_key(name).1;
            if names[..i].contains(name) {
                let msg = format!("Not unique table/alias: '{bare}'");
                return Err(EngineError::Unsupported(msg));
            }
            let table = cat.get(name).map(|t| &t.schema().name);
            let key = match what {
                Dropped::View => cat.view(name).map(|v| &v.name),
                Dropped::Table => table,
                Dropped::Temporary => {
                    table.filter(|k| split_key(k).1.starts_with(Catalog::TEMP_NAME_MARKER))
                }
            };
            if let Some(key) = key {
                keys.push(key.clone());
                continue;
            }
            let shown = format!("{}.{bare}", database_of(name).unwrap_or(database));
            if what == Dropped::View && table.is_some() {
                notes.push((1347, format!("'{shown}' is not VIEW")));
            } else {
                notes.push((1051, format!("Unknown table '{shown}'")));
                unknown.push(shown);
            }
        }
        if !if_exists && let Some((_, first)) = notes.first() {
            return Err(EngineError::Unsupported(match unknown.as_slice() {
                [] => first.clone(),
                all => format!("Unknown table '{}'", all.join(",")),
            }));
        }
        for (code, message) in notes {
            self.mysql_note(code, message);
        }
        Ok(keys)
    }
}
