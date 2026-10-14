//! The operators `CREATE OPERATOR` makes (`pg_operator`), by their name
//! and argument types (FILE_VERSION 121; its estimators and flags 124).

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32};
use crate::{Catalog, OidClass, StorageError};

/// An operator's identity: its key (`schema\0op`, bare in `public`), its
/// left type (empty for a prefix operator) and its right type, the types
/// as their keys.
pub type OperatorKey = (String, String, String);

/// One user operator: the function it calls (its storage key; empty for a
/// shell a commutator or negator named before it was made), the operators
/// named its commutator and negator, its owner, the selectivity
/// estimators it names (built-in function names) and whether it hashes and
/// merges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorDef {
    pub function: String,
    pub commutator: Option<String>,
    pub negator: Option<String>,
    pub owner: String,
    pub restrict: Option<String>,
    pub join: Option<String>,
    pub hashes: bool,
    pub merges: bool,
}

/// The key an operator is numbered under.
#[must_use]
pub fn operator_oid_key((name, left, right): &OperatorKey) -> String {
    alloc::format!("{name}\u{1f}{left}\u{1f}{right}")
}

impl Catalog {
    #[must_use]
    pub fn user_operator(&self, key: &OperatorKey) -> Option<&OperatorDef> {
        self.user_operators.get(key)
    }

    #[must_use]
    pub fn has_user_operators(&self) -> bool {
        !self.user_operators.is_empty()
    }

    /// Every user operator.
    pub fn user_operators(&self) -> impl Iterator<Item = (&OperatorKey, &OperatorDef)> {
        self.user_operators.iter()
    }

    /// The operators a name reaches: one written with its schema there,
    /// a bare one in each schema of the search path, nearest first.
    #[must_use]
    pub fn operators_named(&self, written: &str) -> Vec<(&OperatorKey, &OperatorDef)> {
        let names: Vec<String> = if spg_sql::namespace::is_qualified(written) {
            alloc::vec![spg_sql::namespace::qualified_key(
                spg_sql::namespace::schema_of(written),
                spg_sql::namespace::bare_of(written),
            )]
        } else {
            let path = self.object_path();
            path.iter()
                .map(|s| spg_sql::namespace::qualified_key(s, written))
                .collect()
        };
        names
            .iter()
            .flat_map(|n| {
                self.user_operators
                    .iter()
                    .filter(move |((k, ..), _)| k == n)
            })
            .collect()
    }

    /// Make an operator and number it.
    pub fn add_user_operator(&mut self, key: OperatorKey, def: OperatorDef) {
        self.assign_oid(OidClass::Operator, &operator_oid_key(&key));
        self.user_operators.make_mut().insert(key, def);
    }

    /// Replace an operator's definition, keeping its number.
    pub fn set_user_operator(&mut self, key: OperatorKey, def: OperatorDef) {
        self.user_operators.make_mut().insert(key, def);
    }

    /// Move an operator under another key (another schema), keeping its
    /// number; `false` when the new key is taken.
    pub fn rekey_user_operator(&mut self, from: &OperatorKey, to: OperatorKey) -> bool {
        if self.user_operators.contains_key(&to) {
            return false;
        }
        let Some(def) = self.user_operators.make_mut().remove(from) else {
            return false;
        };
        self.move_oid(
            OidClass::Operator,
            &operator_oid_key(from),
            &operator_oid_key(&to),
        );
        self.user_operators.make_mut().insert(to, def);
        true
    }

    /// Drop an operator; `true` when there was one.
    pub fn drop_user_operator(&mut self, key: &OperatorKey) -> bool {
        let gone = self.user_operators.make_mut().remove(key).is_some();
        if gone {
            self.forget_oid(OidClass::Operator, &operator_oid_key(key));
        }
        gone
    }

    /// `[u32 n]([str name][str left][str right][str fn][str com][str neg][str owner]
    /// [str restrict][str join][u8 hashes | merges << 1] × n)`, an empty string for none.
    pub(crate) fn write_user_operators(&self, out: &mut Vec<u8>) {
        write_u32(
            out,
            u32::try_from(self.user_operators.len()).expect("≤ 4G operators"),
        );
        for ((name, left, right), def) in self.user_operators.iter() {
            for s in [name, left, right, &def.function] {
                write_str(out, s);
            }
            write_str(out, def.commutator.as_deref().unwrap_or(""));
            write_str(out, def.negator.as_deref().unwrap_or(""));
            write_str(out, &def.owner);
            write_str(out, def.restrict.as_deref().unwrap_or(""));
            write_str(out, def.join.as_deref().unwrap_or(""));
            out.push(u8::from(def.hashes) | u8::from(def.merges) << 1);
        }
    }

    pub(crate) fn read_user_operators(
        &mut self,
        cur: &mut Cursor,
        version: u8,
    ) -> Result<(), StorageError> {
        let some = |s: String| (!s.is_empty()).then_some(s);
        for _ in 0..cur.read_u32()? {
            let key = (cur.read_str()?, cur.read_str()?, cur.read_str()?);
            let mut def = OperatorDef {
                function: cur.read_str()?,
                commutator: some(cur.read_str()?),
                negator: some(cur.read_str()?),
                owner: cur.read_str()?,
                restrict: None,
                join: None,
                hashes: false,
                merges: false,
            };
            if version >= 124 {
                def.restrict = some(cur.read_str()?);
                def.join = some(cur.read_str()?);
                let flags = cur.read_u8()?;
                (def.hashes, def.merges) = (flags & 1 != 0, flags & 2 != 0);
            }
            self.user_operators.make_mut().insert(key, def);
        }
        Ok(())
    }
}
