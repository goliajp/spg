//! Sequences: `CREATE SEQUENCE`'s, and the one a serial column implies,
//! with the OID each takes.

use alloc::format;
use alloc::string::{String, ToString};

use crate::{Catalog, NonTableKind, OidClass, SequenceDef, StorageError};

impl Catalog {
    /// Does column `column` of the table keyed `table` own a sequence?
    #[must_use]
    pub fn owns_sequence(&self, table: &str, column: &str) -> bool {
        let owner = |s: &SequenceDef| {
            s.owned_by
                .as_ref()
                .is_some_and(|(t, c)| t == table && c == column)
        };
        self.sequences.values().any(owner)
    }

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
        if self.sequences.contains_key(new)
            || self.by_name.contains_key(new)
            || self.views.contains_key(new)
            || self.composite_types().contains_key(new)
        {
            return Err(StorageError::Corrupt(format!(
                "relation \"{}\" already exists",
                crate::shown_relname(new)
            )));
        }
        // a sequence has no row type: a type of the name is no obstacle
        Self::not_a_statements_name(new)?;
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

    /// Write down that the identity column `column` of `table_key` counts in
    /// the sequence keyed `seq`, which its name no longer implies: the
    /// column's number becomes that sequence's.
    pub fn keep_identity_sequence(&mut self, table_key: &str, column: &str, seq: &str) {
        if let Some(key) = self.serial_key(table_key, column)
            && let Some(oid) = self.oid_of(OidClass::Sequence, seq)
        {
            let oids = self.oids.make_mut();
            oids.insert((OidClass::SerialSequence, key), oid);
        }
    }

    /// The sequence [`Self::keep_identity_sequence`] wrote down.
    #[must_use]
    pub fn renamed_identity_sequence(&self, table_key: &str, column: &str) -> Option<&str> {
        let key = self.serial_key(table_key, column)?;
        let oid = self.oid_of(OidClass::SerialSequence, &key)?;
        self.object_for_oid(OidClass::Sequence, oid)
    }

    /// Take each sequence, by key, forward to a value handed out already.
    pub fn raise_sequences(&mut self, drawn: &[(String, i64)]) {
        for (key, last) in drawn {
            let behind = |s: &SequenceDef| {
                let further = if s.increment > 0 {
                    *last > s.last_value
                } else {
                    *last < s.last_value
                };
                !s.is_called || further
            };
            if self.sequences.get(key).is_some_and(behind)
                && let Some(s) = self.sequences.make_mut().get_mut(key)
            {
                s.last_value = *last;
                s.is_called = true;
            }
        }
    }

    /// Whether no sequence was made, renamed, dropped or moved between this
    /// catalog and `other`.
    #[must_use]
    pub fn same_sequences(&self, other: &Self) -> bool {
        self.sequences.same_arc(&other.sequences) && self.same_oids(other)
    }

    /// Whether this catalog and `other` share their OID registry: neither
    /// made, renamed or dropped anything the other did not.
    #[must_use]
    pub fn same_oids(&self, other: &Self) -> bool {
        self.oids.same_arc(&other.oids)
    }

    /// A serial column stopped being one, or went away.
    pub fn forget_serial(&mut self, table_key: &str, column: &str) {
        if let Some(key) = self.serial_key(table_key, column) {
            self.forget_oid(OidClass::SerialSequence, &key);
        }
    }

    /// A column was renamed; the sequences it owns, and the OID a serial's
    /// has before it is made, stay its own.
    pub fn move_serial(&mut self, table_key: &str, old: &str, new: &str) {
        let owned: alloc::vec::Vec<String> = (self.sequences.iter())
            .filter(|(_, s)| (s.owned_by.as_ref()).is_some_and(|(t, c)| t == table_key && c == old))
            .map(|(k, _)| k.clone())
            .collect();
        for key in owned {
            self.mark_nontable_dirty(NonTableKind::Sequence, &key);
            if let Some(s) = self.sequences.make_mut().get_mut(&key) {
                s.owned_by = Some((table_key.to_string(), new.to_string()));
            }
        }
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
