//! Text search configurations `CREATE TEXT SEARCH CONFIGURATION` made
//! (`pg_ts_config`, `pg_ts_config_map`), by their key (FILE_VERSION
//! 112+). The built-in ones are PostgreSQL's own and are not stored.

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, OidClass, StorageError};

/// One user text search configuration. Its parser is always `default`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsConfigDef {
    /// The schema-qualified key, as relations are keyed.
    pub key: String,
    /// Each mapped token type (its `ts_token_type` id, ascending) and the
    /// dictionaries it is offered to, in order.
    pub map: Vec<(i32, Vec<String>)>,
    pub owner: Option<String>,
}

impl Catalog {
    pub fn ts_configs(&self) -> impl Iterator<Item = &TsConfigDef> {
        self.ts_configs.values()
    }

    #[must_use]
    pub fn ts_config(&self, key: &str) -> Option<&TsConfigDef> {
        self.ts_configs.get(key)
    }

    /// Record `def` and give it an OID; `false` when the key is taken.
    pub fn create_ts_config(&mut self, def: TsConfigDef) -> bool {
        if self.ts_configs.contains_key(&def.key) {
            return false;
        }
        self.assign_oid(OidClass::TsConfig, &def.key);
        self.ts_configs.make_mut().insert(def.key.clone(), def);
        true
    }

    pub fn drop_ts_config(&mut self, key: &str) -> bool {
        let gone = self.ts_configs.make_mut().remove(key).is_some();
        if gone {
            self.forget_oid(OidClass::TsConfig, key);
        }
        gone
    }

    /// Rename (or move to another schema) keeping the OID; `false` when
    /// `old` is missing or `new` is taken.
    pub fn rekey_ts_config(&mut self, old: &str, new: &str) -> bool {
        if !self.ts_configs.contains_key(old) || self.ts_configs.contains_key(new) {
            return false;
        }
        let map = self.ts_configs.make_mut();
        let mut def = map.remove(old).expect("checked");
        def.key = String::from(new);
        map.insert(String::from(new), def);
        self.move_oid(OidClass::TsConfig, old, new);
        true
    }

    pub fn set_ts_config_owner(&mut self, key: &str, owner: &str) {
        if let Some(def) = self.ts_configs.make_mut().get_mut(key) {
            def.owner = Some(String::from(owner));
        }
    }

    pub fn set_ts_config_map(&mut self, key: &str, map: Vec<(i32, Vec<String>)>) {
        if let Some(def) = self.ts_configs.make_mut().get_mut(key) {
            def.map = map;
        }
    }

    pub(crate) fn write_ts_configs(&self, out: &mut Vec<u8>) {
        write_u32(
            out,
            u32::try_from(self.ts_configs.len()).expect("≤ 4G configurations"),
        );
        for def in self.ts_configs.values() {
            write_str(out, &def.key);
            write_u32(out, u32::try_from(def.map.len()).expect("≤ 4G types"));
            for (ty, dicts) in &def.map {
                write_u32(out, ty.cast_unsigned());
                write_u32(out, u32::try_from(dicts.len()).expect("≤ 4G dicts"));
                for d in dicts {
                    write_str(out, d);
                }
            }
            match &def.owner {
                Some(o) => {
                    out.push(1);
                    write_str(out, o);
                }
                None => out.push(0),
            }
        }
    }

    pub(crate) fn read_ts_configs(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        let configs = self.ts_configs.make_mut();
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            let mut map = Vec::new();
            for _ in 0..cur.read_u32()? {
                let ty = cur.read_u32()?.cast_signed();
                let mut dicts = Vec::new();
                for _ in 0..cur.read_u32()? {
                    dicts.push(cur.read_str()?);
                }
                map.push((ty, dicts));
            }
            let owner = match cur.read_u8()? {
                0 => None,
                _ => Some(cur.read_str()?),
            };
            configs.insert(key.clone(), TsConfigDef { key, map, owner });
        }
        Ok(())
    }
}
