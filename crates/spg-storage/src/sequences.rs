//! Sequences: `CREATE SEQUENCE`'s, and the one a serial column implies,
//! with the OID each takes.

use alloc::format;
use alloc::string::{String, ToString};

use crate::{Catalog, NonTableKind, OidClass, SequenceDef, StorageError};

impl Catalog {
    /// v7.17.0 — register a new SEQUENCE. Errors if `name`
    /// collides with an existing sequence and `if_not_exists`
    /// is false.
    pub fn create_sequence(
        &mut self,
        def: SequenceDef,
        if_not_exists: bool,
    ) -> Result<(), StorageError> {
        if self.sequences.contains_key(&def.name) {
            if if_not_exists {
                return Ok(());
            }
            // v7.39 (read01 round 47) — a sequence is a relation to PG (42P07).
            return Err(StorageError::Corrupt(format!(
                "relation \"{}\" already exists",
                crate::shown_relname(&def.name)
            )));
        }
        self.relation_name_free(&def.name, true)?;
        self.mark_nontable_dirty(NonTableKind::Sequence, &def.name);
        self.assign_relation_oid(OidClass::Sequence, &def.name);
        self.sequences.make_mut().insert(def.name.clone(), def);
        Ok(())
    }

    /// v7.39 (read01 round 49) — `ALTER SEQUENCE old RENAME TO new`.
    /// Errors when `old` is missing or `new` is taken; the SequenceDef's own
    /// `name` field is rewritten so it stays self-describing.
    pub fn rename_sequence(&mut self, old: &str, new: &str) -> Result<(), StorageError> {
        if !self.sequences.contains_key(old) {
            return Err(StorageError::Corrupt(format!(
                "relation \"{old}\" does not exist"
            )));
        }
        if self.sequences.contains_key(new) {
            return Err(StorageError::Corrupt(format!(
                "relation \"{}\" already exists",
                crate::shown_relname(new)
            )));
        }
        self.mark_nontable_dirty(NonTableKind::Sequence, old);
        self.mark_nontable_dirty(NonTableKind::Sequence, new);
        if let Some(mut def) = self.sequences.make_mut().remove(old) {
            def.name = new.to_string();
            self.sequences.make_mut().insert(new.to_string(), def);
        }
        self.move_oid(OidClass::Sequence, old, new);
        Ok(())
    }

    /// v7.17.0 — remove a SEQUENCE by name. Returns `true` if a
    /// sequence was removed, `false` if none matched. Caller
    /// surfaces IF EXISTS semantics.
    pub fn drop_sequence(&mut self, name: &str) -> bool {
        self.mark_nontable_dirty(NonTableKind::Sequence, name);
        let gone = self.sequences.make_mut().remove(name).is_some();
        if gone {
            self.forget_oid(OidClass::Sequence, name);
        }
        gone
    }

    /// The registry key of the sequence a serial column of `table_key`
    /// implies: its table's OID and the column. The sequence's own name is
    /// derived from the table's and the column's, and a rename of either
    /// keeps the sequence (and its OID) on PostgreSQL.
    #[must_use]
    pub fn serial_key(&self, table_key: &str, column: &str) -> Option<String> {
        let table = self.oid_of(OidClass::Table, table_key)?;
        Some(alloc::format!("{table}/{column}"))
    }

    /// A column of `table_key` became serial: its implied sequence takes
    /// an OID, unless it already has one.
    pub fn register_serial(&mut self, table_key: &str, column: &str) {
        let Some(key) = self.serial_key(table_key, column) else {
            return;
        };
        if self.oid_of(OidClass::SerialSequence, &key).is_none() {
            self.assign_serial_oid(table_key, &key);
        }
    }

    /// A serial column stopped being one, or went away.
    pub fn forget_serial(&mut self, table_key: &str, column: &str) {
        if let Some(key) = self.serial_key(table_key, column) {
            self.forget_oid(OidClass::SerialSequence, &key);
        }
    }

    /// A serial column was renamed; its sequence keeps its OID.
    pub fn move_serial(&mut self, table_key: &str, old: &str, new: &str) {
        if let (Some(from), Some(to)) = (
            self.serial_key(table_key, old),
            self.serial_key(table_key, new),
        ) {
            self.move_oid(OidClass::SerialSequence, &from, &to);
        }
    }

    fn assign_serial_oid(&mut self, table_key: &str, key: &str) {
        if spg_sql::namespace::bare_of(table_key).starts_with(Self::TEMP_NAME_MARKER) {
            self.assign_transient_oid(OidClass::SerialSequence, key);
        } else {
            self.assign_oid(OidClass::SerialSequence, key);
        }
    }
}
