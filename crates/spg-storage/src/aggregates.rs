//! Aggregates `CREATE AGGREGATE` made (`pg_aggregate`, and their `pg_proc`
//! rows), by the same signature key a function has (FILE_VERSION 112+).
//! Their OIDs come from the functions' registry, as `pg_proc` numbers both.

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, OidClass, StorageError};

/// One user aggregate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggregateDef {
    /// The name, keyed as a function's is.
    pub name: String,
    /// The argument types, `()` for `(*)`.
    pub args_repr: String,
    /// The state transition function's signature key.
    pub sfunc: String,
    pub stype: String,
    /// `INITCOND` as written; `None` is a NULL initial state.
    pub initcond: Option<String>,
    /// The final function's signature key.
    pub finalfunc: Option<String>,
    pub finalfunc_extra: bool,
    /// The other attributes, lowercased keys, as written; kept for the
    /// catalog and a dump.
    pub options: Vec<(String, String)>,
    pub owner: Option<String>,
}

impl AggregateDef {
    /// The key it is filed under.
    #[must_use]
    pub fn key(&self) -> String {
        crate::function_signature_key(&self.name, &self.args_repr)
    }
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
    /// The aggregates made in the session's database.
    pub fn aggregates(&self) -> impl Iterator<Item = &AggregateDef> {
        (self.aggregates.values()).filter(|a| self.in_current_database(&a.name))
    }

    #[must_use]
    pub fn aggregate(&self, key: &str) -> Option<&AggregateDef> {
        self.aggregates.get(key)
    }

    /// The aggregates a written name reaches, as for a function: a
    /// qualified name only its schema's, a bare one each schema's on the
    /// path, in path order.
    #[must_use]
    pub fn aggregates_on_path(&self, written: &str) -> Vec<&AggregateDef> {
        use spg_sql::namespace::{bare_of, is_qualified, schema_of};
        let named = |key: &str| {
            self.aggregates
                .values()
                .filter(move |a| a.name == key)
                .collect::<Vec<_>>()
        };
        if is_qualified(written) {
            return named(&self.here(schema_of(written), bare_of(written)));
        }
        self.object_path()
            .iter()
            .flat_map(|schema| named(&self.here(schema, written)))
            .collect()
    }

    /// Record `def` and give it an OID; `false` when the key is taken.
    pub fn create_aggregate(&mut self, def: AggregateDef) -> bool {
        let key = def.key();
        if self.aggregates.contains_key(&key) {
            return false;
        }
        self.assign_oid(OidClass::Function, &key);
        self.aggregates.make_mut().insert(key, def);
        true
    }

    /// `CREATE OR REPLACE`: the same key, the same OID, the new definition.
    pub fn replace_aggregate(&mut self, def: AggregateDef) {
        self.aggregates.make_mut().insert(def.key(), def);
    }

    pub fn drop_aggregate(&mut self, key: &str) -> bool {
        let gone = self.aggregates.make_mut().remove(key).is_some();
        if gone {
            self.forget_oid(OidClass::Function, key);
        }
        gone
    }

    /// Rename (or move to another schema) keeping the OID; `false` when
    /// `key` is missing or the new key is taken.
    pub fn rename_aggregate(&mut self, key: &str, name: &str) -> bool {
        let Some(mut def) = self.aggregates.get(key).cloned() else {
            return false;
        };
        def.name = String::from(name);
        let new = def.key();
        if self.aggregates.contains_key(&new) {
            return false;
        }
        let map = self.aggregates.make_mut();
        map.remove(key);
        map.insert(new.clone(), def);
        self.move_oid(OidClass::Function, key, &new);
        true
    }

    /// Point every aggregate whose state or final function is `old` at
    /// `new`, the function's key after a move or a rename.
    pub(crate) fn retarget_aggregate_functions(&mut self, old: &str, new: &str) {
        let uses = |d: &AggregateDef| d.sfunc == old || d.finalfunc.as_deref() == Some(old);
        if !self.aggregates.values().any(uses) {
            return;
        }
        for d in self.aggregates.make_mut().values_mut() {
            if d.sfunc == old {
                d.sfunc = String::from(new);
            }
            if d.finalfunc.as_deref() == Some(old) {
                d.finalfunc = Some(String::from(new));
            }
        }
    }

    pub fn set_aggregate_owner(&mut self, key: &str, owner: &str) {
        if let Some(def) = self.aggregates.make_mut().get_mut(key) {
            def.owner = Some(String::from(owner));
        }
    }

    pub(crate) fn write_aggregates(&self, out: &mut Vec<u8>) {
        write_u32(
            out,
            u32::try_from(self.aggregates.len()).expect("≤ 4G aggregates"),
        );
        for def in self.aggregates.values() {
            write_str(out, &def.name);
            write_str(out, &def.args_repr);
            write_str(out, &def.sfunc);
            write_str(out, &def.stype);
            write_opt(out, def.initcond.as_deref());
            write_opt(out, def.finalfunc.as_deref());
            out.push(u8::from(def.finalfunc_extra));
            write_u32(out, u32::try_from(def.options.len()).expect("≤ 4G options"));
            for (k, v) in &def.options {
                write_str(out, k);
                write_str(out, v);
            }
            write_opt(out, def.owner.as_deref());
        }
    }

    pub(crate) fn read_aggregates(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        let map = self.aggregates.make_mut();
        for _ in 0..cur.read_u32()? {
            let (name, args_repr) = (cur.read_str()?, cur.read_str()?);
            let (sfunc, stype) = (cur.read_str()?, cur.read_str()?);
            let (initcond, finalfunc) = (read_opt(cur)?, read_opt(cur)?);
            let finalfunc_extra = cur.read_u8()? != 0;
            let mut options = Vec::new();
            for _ in 0..cur.read_u32()? {
                options.push((cur.read_str()?, cur.read_str()?));
            }
            let def = AggregateDef {
                name,
                args_repr,
                sfunc,
                stype,
                initcond,
                finalfunc,
                finalfunc_extra,
                options,
                owner: read_opt(cur)?,
            };
            map.insert(def.key(), def);
        }
        Ok(())
    }
}
