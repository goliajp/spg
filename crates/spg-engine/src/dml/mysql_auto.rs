//! MySQL's AUTO_INCREMENT counter, as InnoDB keeps it: an INSERT of `n`
//! rows takes its `n` values before any row is read, and keeps them
//! whatever becomes of the statement or its transaction, so a failed,
//! ignored, conflicting or rolled-back insert leaves a gap and the next
//! one does not hand its values out again. The counter is the column's
//! implicit sequence, which only moves forward.
//!
//! The values are taken when the first row reaches the table, though, and
//! MySQL 9.7.4 gives them back when that row is refused before it gets in:
//! for a value too long, out of range or not a number, a NULL into NOT
//! NULL, a CHECK, a foreign key or a BEFORE trigger, the statement takes
//! none, however many rows it has, and leaves `LAST_INSERT_ID()` alone. A
//! duplicate key keeps them, and so does an AFTER trigger or a later row
//! refusing the statement: by then MySQL has written the first row.

use crate::Engine;

/// Each sequence a MySQL INSERT reserved on, where it stood before, and
/// the last value the reservation took; `LAST_INSERT_ID()` before it; and
/// whether the rows reached the table's own unique keys.
#[derive(Debug)]
pub(crate) struct AutoUndo(
    alloc::vec::Vec<(alloc::string::String, i64, bool, i64)>,
    i64,
    bool,
);

impl Engine {
    /// Take `n` values of each AUTO_INCREMENT column of `table` for the
    /// statement about to insert `n` rows; the rows draw them from where
    /// the counter stood. Answers where the counters stood before.
    pub(super) fn reserve_mysql_auto(&mut self, table: &str, n: usize) -> Option<AutoUndo> {
        let t = self.active_catalog().get(table)?;
        let cat = self.active_catalog();
        let autos: alloc::vec::Vec<(usize, alloc::string::String)> = (t.schema().columns.iter())
            .enumerate()
            .filter(|(_, c)| c.auto_increment)
            .map(|(i, c)| {
                (
                    i,
                    crate::auto_counter::column_counter_sequence(cat, &t.schema().name, c),
                )
            })
            .collect();
        let count = i64::try_from(n).unwrap_or(i64::MAX);
        let last_id = self
            .sess()
            .last_insert_id
            .load(core::sync::atomic::Ordering::Relaxed);
        let mut undo = AutoUndo(alloc::vec::Vec::new(), last_id, false);
        for (i, seq) in autos {
            self.ensure_implicit_sequence(&seq);
            let Some(seed) = self.mysql_counter_next(table, i, &seq) else {
                continue;
            };
            let before = self
                .live_sequence(&seq)
                .map(|s| (s.last_value, s.is_called));
            let end = seed.saturating_add(count - 1);
            self.advance_sequence(&seq, end);
            if let Some((last, called)) = before {
                undo.0.push((seq, last, called, end));
            }
        }
        Some(undo)
    }

    /// Run the INSERT, and give its reservation back when it is refused
    /// with it still in hand. An INSERT a trigger runs keeps its own.
    pub(super) fn insert_giving_back(
        &mut self,
        stmt: spg_sql::ast::InsertStatement,
        places: super::RowPlaces<'_>,
    ) -> Result<crate::QueryResult, crate::EngineError> {
        let outer = self.sess_mut().mysql_auto_undo.take();
        let done = self.exec_insert_inner(stmt, (super::InsertScope::Statement, places));
        let undo = core::mem::replace(&mut self.sess_mut().mysql_auto_undo, outer);
        if let (Err(e), Some(undo)) = (&done, undo) {
            self.give_back_mysql_auto(e, undo);
        }
        done
    }

    /// The statement's rows are about to be held to the table's own keys.
    pub(crate) fn mysql_keys_checked(&mut self) {
        if let Some(undo) = self.sess_mut().mysql_auto_undo.as_mut() {
            undo.2 = true;
        }
    }

    /// The statement's first row is in the table: its values are taken for good.
    pub(crate) fn mysql_first_row_in(&mut self) {
        self.sess_mut().mysql_auto_undo = None;
    }

    /// MySQL writes the rows one at a time, the first before the second
    /// is looked at: once `row` (the first, past its BEFORE triggers)
    /// holds alone to NOT NULL, CHECK and its foreign keys, it is in, and
    /// a later row refused does not give the values back.
    pub(crate) fn mysql_first_row_checked(
        &mut self,
        (table, key): (&str, &str),
        columns: &[spg_storage::ColumnSchema],
        row: Option<&alloc::vec::Vec<spg_storage::Value<'static>>>,
        generate: bool,
    ) -> Result<(), crate::EngineError> {
        let Some(row) = row.filter(|_| self.sess().mysql_auto_undo.is_some()) else {
            return Ok(());
        };
        let mut rows = alloc::vec![row.clone()];
        if generate {
            super::apply_generated_stored_columns(self, columns, &mut rows, true)?;
        }
        let sess = self.dml_session();
        let fks = (self.active_catalog().get_by_key(key))
            .map(|t| t.schema().foreign_keys.clone())
            .unwrap_or_default();
        let fks = self.firing_checks(table, fks, 0);
        let fks = self.immediate_fks(&fks);
        let cat = self.active_catalog();
        let lands = crate::constraints::enforce_not_null(cat, key, &rows).is_ok()
            && crate::constraints::enforce_check_constraints(self, key, &rows, Some(&sess)).is_ok()
            && (fks.is_empty()
                || crate::constraints::enforce_fk_inserts(
                    cat,
                    table,
                    &fks,
                    &rows,
                    true,
                    &self.check_snapshot(),
                )
                .is_ok());
        if lands {
            self.mysql_first_row_in();
        }
        Ok(())
    }

    /// `rows` of the statement were begun: past the first, the values are
    /// taken for good. Hands `e` through.
    pub(super) fn mysql_rows_begun<E>(&mut self, rows: usize, e: E) -> E {
        if rows > 1 {
            self.sess_mut().mysql_auto_undo = None;
        }
        e
    }

    /// The INSERT that reserved `undo` failed: unless a duplicate key in
    /// the table itself refused it (one in a table a BEFORE trigger writes
    /// gives the values back), the counters go back to where they stood,
    /// each only if nothing drew past the reservation meanwhile.
    fn give_back_mysql_auto(&mut self, e: &crate::EngineError, undo: AutoUndo) {
        (self.sess().last_insert_id).store(undo.1, core::sync::atomic::Ordering::Relaxed);
        let (code, msg) = crate::sqlstate::error_to_wire(e);
        if undo.2 && (code == "23505" || msg.starts_with("Duplicate entry '")) {
            return;
        }
        self.restore_mysql_auto_counters(undo);
    }

    pub(crate) fn release_unused_mysql_auto(&mut self) {
        if let Some(undo) = self.sess_mut().mysql_auto_undo.take() {
            self.restore_mysql_auto_counters(undo);
        }
    }

    fn restore_mysql_auto_counters(&mut self, undo: AutoUndo) {
        for (seq, last, called, end) in undo.0 {
            let untouched = self
                .live_sequence(&seq)
                .is_some_and(|s| s.is_called && s.last_value == end);
            if untouched {
                self.put_sequence_back(&seq, last, called);
            }
        }
    }

    /// The value `table`'s AUTO_INCREMENT column hands out next, as SHOW
    /// CREATE TABLE and `information_schema.tables` report it: past every
    /// value reserved, not only past the rows that remain.
    pub(crate) fn mysql_next_auto(&self, table: &str) -> Option<i64> {
        let t = self.active_catalog().get(table)?;
        let (i, col) = (t.schema().columns.iter().enumerate()).find(|(_, c)| c.auto_increment)?;
        let key = &t.schema().name;
        let seq = crate::auto_counter::column_counter_sequence(self.active_catalog(), key, col);
        self.mysql_counter_next(table, i, &seq)
    }

    fn mysql_counter_next(&self, table: &str, i: usize, seq: &str) -> Option<i64> {
        let base = self.active_catalog().get(table)?.next_auto_value(i)?;
        let floor = (self.live_sequence(seq)).map_or(i64::MIN, |s| {
            if s.is_called {
                s.last_value + 1
            } else {
                s.last_value
            }
        });
        Some(base.max(floor))
    }
}
