//! Immediate INSERT key checks and the foreign key checks shared with MERGE.

use alloc::vec::Vec;

use spg_storage::{ExclusionConstraint, ForeignKeyConstraint, UniquenessConstraint, Value};

use crate::{Engine, EngineError, enforce_fk_inserts};

/// Which statement owns an INSERT's end-of-statement checks and triggers.
#[derive(Clone, Copy)]
pub(super) enum InsertScope {
    Statement,
    Merge,
    MergeAtEnd,
    MergeForeignKeysAtEnd,
}

impl InsertScope {
    pub(super) fn foreign_keys_at_end(self) -> bool {
        matches!(self, Self::MergeAtEnd | Self::MergeForeignKeysAtEnd)
    }
}

impl Engine {
    pub(super) fn check_insert_keys(
        &mut self,
        (name, key): (&str, &str),
        (uniqueness, exclusions, fks): (
            &[UniquenessConstraint],
            &[ExclusionConstraint],
            Vec<ForeignKeyConstraint>,
        ),
        values: &[Vec<Value<'static>>],
        scope: InsertScope,
    ) -> Result<(), EngineError> {
        self.mysql_keys_checked();
        crate::constraints::enforce_unique_keys_inserts(
            self.active_catalog(),
            key,
            uniqueness,
            values,
            self.sess().speaks_mysql,
            &self.check_snapshot(),
        )?;
        let mut exclusions_now = self.exclusions_checked_now(exclusions);
        if matches!(scope, InsertScope::MergeAtEnd) {
            exclusions_now.retain(|ex| !ex.deferrable);
        }
        crate::constraints::enforce_exclusion_inserts(
            self.active_catalog(),
            key,
            &exclusions_now,
            values,
            &self.check_snapshot(),
        )?;
        // a key is checked last, after CHECK, row security and uniqueness, and
        // only for the rows ON CONFLICT kept: PostgreSQL checks it once the
        // row is in, so a row DO NOTHING skipped is never checked
        if !scope.foreign_keys_at_end() {
            self.inserted_keys_hold(name, fks, values)?;
        }
        Ok(())
    }

    /// The foreign keys of the rows the statement inserted, once all are in.
    pub(super) fn inserted_keys_hold(
        &mut self,
        table: &str,
        fks: Vec<ForeignKeyConstraint>,
        rows: &[Vec<Value<'static>>],
    ) -> Result<(), EngineError> {
        let fks = self.firing_checks(table, fks, 0);
        if fks.is_empty() || rows.is_empty() {
            return Ok(());
        }
        let now = self.immediate_fks(&fks);
        self.note_deferred_fk_rows(table, &fks, rows);
        if now.is_empty() {
            return Ok(());
        }
        let (cat, live) = (self.active_catalog(), self.check_snapshot());
        let found = enforce_fk_inserts(cat, table, &now, rows, self.sess().speaks_mysql, &live)?;
        self.wait_for_versions(&found.waits.0)?;
        self.rely_on_fk_keys(found.relies_on)
    }
}
