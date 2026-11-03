//! Built-in objects a superuser changed or dropped (FILE_VERSION 112+).
//!
//! The first change to a built-in collation, conversion, text search
//! configuration or aggregate takes it over as an object like one CREATE
//! made, under its own OID; from then on the built-in is hidden, and a drop
//! leaves it hidden.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_u32};
use crate::{Catalog, OidClass, StorageError};

impl Catalog {
    /// Whether built-in `oid` of `class` was taken over or dropped.
    #[must_use]
    pub fn builtin_hidden(&self, class: OidClass, oid: u32) -> bool {
        self.hidden_builtins.contains(&(class, oid))
    }

    /// Whether any built-in of `class` was taken over or dropped.
    #[must_use]
    pub fn hides_any_builtin(&self, class: OidClass) -> bool {
        self.hidden_builtins
            .range((class, 0)..=(class, u32::MAX))
            .next()
            .is_some()
    }

    /// Hide built-in `oid` of `class`; an object taking it over is filed
    /// under `key` with that same OID.
    pub fn hide_builtin(&mut self, class: OidClass, oid: u32, key: Option<&str>) {
        self.hidden_builtins.make_mut().insert((class, oid));
        if let Some(key) = key {
            self.oids.make_mut().insert((class, String::from(key)), oid);
        }
    }

    /// Show built-in `oid` of `class` again, the object that took it over
    /// being gone.
    pub fn unhide_builtin(&mut self, class: OidClass, oid: u32) {
        self.hidden_builtins.make_mut().remove(&(class, oid));
    }

    pub(crate) fn write_hidden_builtins(&self, out: &mut Vec<u8>) {
        write_u32(
            out,
            u32::try_from(self.hidden_builtins.len()).expect("≤ 4G built-ins"),
        );
        for (class, oid) in self.hidden_builtins.iter() {
            out.push(*class as u8);
            write_u32(out, *oid);
        }
    }

    pub(crate) fn read_hidden_builtins(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        let mut set = BTreeSet::new();
        for _ in 0..cur.read_u32()? {
            let class = crate::oids::class_of(cur.read_u8()?)?;
            set.insert((class, cur.read_u32()?));
        }
        *self.hidden_builtins.make_mut() = set;
        Ok(())
    }
}
