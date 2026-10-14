//! Text search dictionaries `CREATE TEXT SEARCH DICTIONARY` made
//! (`pg_ts_dict`), by their key (FILE_VERSION 123). The built-in ones are
//! PostgreSQL's own and are not stored.

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, OidClass, StorageError};

/// One user text search dictionary: its template's name and its options,
/// keys folded, in the order written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsDictDef {
    /// The schema-qualified key, as relations are keyed.
    pub key: String,
    pub template: String,
    pub options: Vec<(String, String)>,
    pub owner: Option<String>,
}

impl Catalog {
    pub fn ts_dicts(&self) -> impl Iterator<Item = &TsDictDef> {
        self.ts_dicts.values()
    }

    #[must_use]
    pub fn ts_dict(&self, key: &str) -> Option<&TsDictDef> {
        self.ts_dicts.get(key)
    }

    /// Record `def` and give it an OID; `false` when the key is taken.
    pub fn create_ts_dict(&mut self, def: TsDictDef) -> bool {
        if self.ts_dicts.contains_key(&def.key) {
            return false;
        }
        self.assign_oid(OidClass::TsDict, &def.key);
        self.ts_dicts.make_mut().insert(def.key.clone(), def);
        true
    }

    /// Replace a dictionary's definition, keeping its key and OID.
    pub fn set_ts_dict(&mut self, def: TsDictDef) {
        self.ts_dicts.make_mut().insert(def.key.clone(), def);
    }

    pub fn drop_ts_dict(&mut self, key: &str) -> bool {
        let gone = self.ts_dicts.make_mut().remove(key).is_some();
        if gone {
            self.forget_oid(OidClass::TsDict, key);
        }
        gone
    }

    /// Rename (or move to another schema) keeping the OID; `false` when
    /// `old` is missing or `new` is taken.
    pub fn rekey_ts_dict(&mut self, old: &str, new: &str) -> bool {
        if !self.ts_dicts.contains_key(old) || self.ts_dicts.contains_key(new) {
            return false;
        }
        let map = self.ts_dicts.make_mut();
        let mut def = map.remove(old).expect("checked");
        def.key = String::from(new);
        map.insert(String::from(new), def);
        self.move_oid(OidClass::TsDict, old, new);
        true
    }

    /// `[u32 n]([str key][str template][u32 m]([str k][str v])×m[u8 has][str owner]? × n)`.
    pub(crate) fn write_ts_dicts(&self, out: &mut Vec<u8>) {
        let count = |n: usize| u32::try_from(n).expect("≤ 4G entries");
        write_u32(out, count(self.ts_dicts.len()));
        for def in self.ts_dicts.values() {
            write_str(out, &def.key);
            write_str(out, &def.template);
            write_u32(out, count(def.options.len()));
            for (k, v) in &def.options {
                write_str(out, k);
                write_str(out, v);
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

    pub(crate) fn read_ts_dicts(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let key = cur.read_str()?;
            let template = cur.read_str()?;
            let options = (0..cur.read_u32()?)
                .map(|_| Ok((cur.read_str()?, cur.read_str()?)))
                .collect::<Result<Vec<_>, StorageError>>()?;
            let owner = match cur.read_u8()? {
                0 => None,
                _ => Some(cur.read_str()?),
            };
            let def = TsDictDef {
                key: key.clone(),
                template,
                options,
                owner,
            };
            self.ts_dicts.make_mut().insert(key, def);
        }
        Ok(())
    }
}
