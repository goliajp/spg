//! The temporary namespaces sessions have used: `pg_temp_N`, with its
//! `pg_toast_temp_N`, stays in `pg_namespace` once a session has put a
//! temporary object in it, as on PostgreSQL 18.6, for the next session in
//! the slot to reuse. Each keeps the role that first made it. In the image
//! from FILE_VERSION 141: `[u32 count]([u32 n][str owner]) × count`; an
//! older image has none.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, StorageError};

impl Catalog {
    /// Each used slot's number and the role that first made its namespace.
    #[must_use]
    pub fn temp_slots(&self) -> &BTreeMap<u32, String> {
        &self.temp_slots
    }

    /// Slot `n`'s namespace is in use; the role that made it first stays its owner. The calling
    /// session is in the slot, on its database, which a later session in the slot may not be.
    pub fn note_temp_slot(&mut self, n: usize, owner: &str) {
        let n = u32::try_from(n).unwrap_or(u32::MAX);
        if !self.temp_slots.contains_key(&n) {
            self.temp_slots.make_mut().insert(n, String::from(owner));
        }
        let database = self.names().database.clone();
        if self.temp_slot_databases.get(&n) != Some(&database) {
            self.temp_slot_databases.make_mut().insert(n, database);
        }
    }

    /// 9.0.0 (C8) — does this key belong to the session's database? A
    /// temporary relation's key names no database: it belongs to the one
    /// its slot's session is on.
    #[must_use]
    pub fn in_current_database(&self, key: &str) -> bool {
        let names = self.names();
        let here = names.database.as_deref();
        if let Some(n) = temp_slot_of(key) {
            return self.temp_slot_databases.get(&n).map(Option::as_deref) == Some(here);
        }
        // a statement's own table is in no listing, in any database
        !spg_sql::namespace::is_statement_name(key)
            && (key.starts_with(Self::INTERNAL_NAME_MARKER)
                || spg_sql::namespace::database_of(key) == here)
    }

    /// The key `pg_temp.x` (or the session's own `pg_temp_N.x`) stands for:
    /// `x` in the session's temporary namespace, and only there; a session
    /// with none yet gets a key nothing is stored under.
    pub(crate) fn temp_alias(&self, key: &str) -> Option<String> {
        if !spg_sql::namespace::is_qualified(key) {
            return None;
        }
        let (schema, name) = spg_sql::namespace::split_key(key);
        let prefix = self.names().temp_prefix.clone();
        let own = prefix.as_deref().and_then(|p| {
            let n = p.strip_prefix(Self::TEMP_NAME_MARKER)?.strip_suffix("__")?;
            Some(alloc::format!("pg_temp_{n}"))
        });
        if schema != "pg_temp" && own.as_deref() != Some(schema) {
            return None;
        }
        let prefix = prefix.unwrap_or_else(|| alloc::format!("{}-__", Self::TEMP_NAME_MARKER));
        Some(alloc::format!("{prefix}{name}"))
    }

    pub(crate) fn write_temp_slots(&self, out: &mut Vec<u8>) {
        write_u32(
            out,
            u32::try_from(self.temp_slots.len()).expect("< 4G slots"),
        );
        for (n, owner) in self.temp_slots.iter() {
            write_u32(out, *n);
            write_str(out, owner);
        }
    }

    pub(crate) fn read_temp_slots(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let n = cur.read_u32()?;
            let owner = cur.read_str()?;
            self.temp_slots.make_mut().insert(n, owner);
        }
        Ok(())
    }
}

/// The name a message gives the relation stored at `key`: its bare name,
/// a temporary relation's without the session's prefix (`__spg_temp_1__t` is `t`).
#[must_use]
pub fn shown_relname(key: &str) -> &str {
    let bare = spg_sql::namespace::relname(key);
    bare.strip_prefix(Catalog::TEMP_NAME_MARKER)
        .and_then(|rest| rest.split_once("__"))
        .map_or(bare, |(_, logical)| logical)
}

/// The name the relation stored under `key` was given, whole: its schema,
/// its database and a temporary one's slot taken off.
pub(crate) fn given_name(key: &str) -> &str {
    let bare = spg_sql::namespace::bare_of(key);
    (bare.strip_prefix(Catalog::TEMP_NAME_MARKER))
        .and_then(|rest| rest.split_once("__"))
        .map_or(bare, |(_, logical)| logical)
}

/// The slot `n` of a temporary relation's key `__spg_temp_{n}__x`.
fn temp_slot_of(key: &str) -> Option<u32> {
    let rest = key.strip_prefix(Catalog::TEMP_NAME_MARKER)?;
    rest.split_once("__")?.0.parse().ok()
}
