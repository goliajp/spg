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

    /// Slot `n`'s namespace is in use; the role that made it first stays its owner.
    pub fn note_temp_slot(&mut self, n: u32, owner: &str) {
        if !self.temp_slots.contains_key(&n) {
            self.temp_slots.make_mut().insert(n, String::from(owner));
        }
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
