//! Encoding conversions `CREATE CONVERSION` made (`pg_conversion`),
//! by their key (FILE_VERSION 112+). The built-in ones are PostgreSQL's
//! own and are not stored.

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, OidClass, StorageError};

/// One user encoding conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionDef {
    /// The schema-qualified key, as relations are keyed.
    pub key: String,
    pub source: String,
    pub destination: String,
    /// The built-in function that performs it.
    pub function: String,
    pub is_default: bool,
    pub owner: Option<String>,
}

impl Catalog {
    pub fn conversions(&self) -> impl Iterator<Item = &ConversionDef> {
        self.conversions.values()
    }

    #[must_use]
    pub fn conversion(&self, key: &str) -> Option<&ConversionDef> {
        self.conversions.get(key)
    }

    /// Record `def` and give it an OID; `false` when the key is taken.
    pub fn create_conversion(&mut self, def: ConversionDef) -> bool {
        if self.conversions.contains_key(&def.key) {
            return false;
        }
        self.assign_oid(OidClass::Conversion, &def.key);
        self.conversions.make_mut().insert(def.key.clone(), def);
        true
    }

    pub fn drop_conversion(&mut self, key: &str) -> bool {
        let gone = self.conversions.make_mut().remove(key).is_some();
        if gone {
            self.forget_oid(OidClass::Conversion, key);
        }
        gone
    }

    /// Rename (or move to another schema) keeping the OID; `false` when
    /// `old` is missing or `new` is taken.
    pub fn rekey_conversion(&mut self, old: &str, new: &str) -> bool {
        if !self.conversions.contains_key(old) || self.conversions.contains_key(new) {
            return false;
        }
        let map = self.conversions.make_mut();
        let mut def = map.remove(old).expect("checked");
        def.key = String::from(new);
        map.insert(String::from(new), def);
        self.move_oid(OidClass::Conversion, old, new);
        true
    }

    pub fn set_conversion_owner(&mut self, key: &str, owner: &str) {
        if let Some(def) = self.conversions.make_mut().get_mut(key) {
            def.owner = Some(String::from(owner));
        }
    }

    pub(crate) fn write_conversions(&self, out: &mut Vec<u8>) {
        write_u32(
            out,
            u32::try_from(self.conversions.len()).expect("≤ 4G conversions"),
        );
        for def in self.conversions.values() {
            write_str(out, &def.key);
            write_str(out, &def.source);
            write_str(out, &def.destination);
            write_str(out, &def.function);
            out.push(u8::from(def.is_default));
            match &def.owner {
                Some(o) => {
                    out.push(1);
                    write_str(out, o);
                }
                None => out.push(0),
            }
        }
    }

    pub(crate) fn read_conversions(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        let map = self.conversions.make_mut();
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            let def = ConversionDef {
                key: key.clone(),
                source: cur.read_str()?,
                destination: cur.read_str()?,
                function: cur.read_str()?,
                is_default: cur.read_u8()? != 0,
                owner: match cur.read_u8()? {
                    0 => None,
                    _ => Some(cur.read_str()?),
                },
            };
            map.insert(key, def);
        }
        Ok(())
    }
}
