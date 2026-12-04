//! Collations `CREATE COLLATION` made (`pg_collation`), by their key
//! (FILE_VERSION 112+). The built-in ones are not stored.

pub(crate) mod index_key;

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, OidClass, StorageError};

/// One user collation, with PostgreSQL's `pg_collation` fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollationDef {
    /// The schema-qualified key, as relations are keyed.
    pub key: String,
    /// `c` libc, `i` icu, `b` builtin.
    pub provider: u8,
    pub deterministic: bool,
    /// `collencoding`: -1 for any encoding.
    pub encoding: i32,
    pub collate: Option<String>,
    pub ctype: Option<String>,
    pub locale: Option<String>,
    pub version: Option<String>,
    pub owner: Option<String>,
    /// The name the engine performs it by.
    pub performed_as: String,
}

fn write_opt(out: &mut Vec<u8>, s: Option<&str>) {
    match s {
        Some(s) => {
            out.push(1);
            write_str(out, s);
        }
        None => out.push(0),
    }
}

fn read_opt(cur: &mut Cursor) -> Result<Option<String>, StorageError> {
    Ok(match cur.read_u8()? {
        0 => None,
        _ => Some(cur.read_str()?),
    })
}

impl Catalog {
    pub fn collations(&self) -> impl Iterator<Item = &CollationDef> {
        self.collations.values()
    }

    #[must_use]
    pub fn collation(&self, key: &str) -> Option<&CollationDef> {
        self.collations.get(key)
    }

    /// Record `def` and give it an OID; `false` when the key is taken.
    pub fn create_collation(&mut self, def: CollationDef) -> bool {
        if self.collations.contains_key(&def.key) {
            return false;
        }
        self.assign_oid(OidClass::Collation, &def.key);
        self.collations.make_mut().insert(def.key.clone(), def);
        true
    }

    pub fn drop_collation(&mut self, key: &str) -> bool {
        let gone = self.collations.make_mut().remove(key).is_some();
        if gone {
            self.forget_oid(OidClass::Collation, key);
        }
        gone
    }

    /// Rename (or move to another schema) keeping the OID; `false` when
    /// `old` is missing or `new` is taken.
    pub fn rekey_collation(&mut self, old: &str, new: &str) -> bool {
        if !self.collations.contains_key(old) || self.collations.contains_key(new) {
            return false;
        }
        let map = self.collations.make_mut();
        let mut def = map.remove(old).expect("checked");
        def.key = String::from(new);
        map.insert(String::from(new), def);
        self.move_oid(OidClass::Collation, old, new);
        true
    }

    pub fn collation_mut(&mut self, key: &str) -> Option<&mut CollationDef> {
        self.collations.make_mut().get_mut(key)
    }

    pub(crate) fn write_collations(&self, out: &mut Vec<u8>) {
        write_u32(
            out,
            u32::try_from(self.collations.len()).expect("≤ 4G collations"),
        );
        for def in self.collations.values() {
            write_str(out, &def.key);
            out.push(def.provider);
            out.push(u8::from(def.deterministic));
            write_u32(out, def.encoding.cast_unsigned());
            for s in [
                &def.collate,
                &def.ctype,
                &def.locale,
                &def.version,
                &def.owner,
            ] {
                write_opt(out, s.as_deref());
            }
            write_str(out, &def.performed_as);
        }
    }

    pub(crate) fn read_collations(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        let map = self.collations.make_mut();
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            let def = CollationDef {
                key: key.clone(),
                provider: cur.read_u8()?,
                deterministic: cur.read_u8()? != 0,
                encoding: cur.read_u32()?.cast_signed(),
                collate: read_opt(cur)?,
                ctype: read_opt(cur)?,
                locale: read_opt(cur)?,
                version: read_opt(cur)?,
                owner: read_opt(cur)?,
                performed_as: cur.read_str()?,
            };
            map.insert(key, def);
        }
        Ok(())
    }
}
