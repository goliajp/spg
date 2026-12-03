//! MySQL's AUTO_INCREMENT counter, as InnoDB keeps it: an INSERT of `n`
//! rows takes its `n` values before any row is read, and keeps them
//! whatever becomes of the statement or its transaction, so a failed,
//! ignored, conflicting or rolled-back insert leaves a gap and the next
//! one does not hand its values out again. The counter is the column's
//! implicit sequence, which only moves forward.
//!
//! The values are taken when the first row reaches the table, though, and
//! MySQL 9.7.4 gives them back when that row is refused before it gets in:
//! a one-row INSERT refused for a value too long, out of range or not a
//! number, a NULL into NOT NULL, a CHECK or a foreign key takes none, and
//! leaves `LAST_INSERT_ID()` alone. A duplicate key keeps them. So does a
//! statement refused past its first row, which MySQL has already written.

use crate::Engine;

/// Each sequence a MySQL INSERT reserved on, where it stood before, and
/// the last value the reservation took; and `LAST_INSERT_ID()` before it.
#[derive(Debug)]
pub(crate) struct AutoUndo(
    alloc::vec::Vec<(alloc::string::String, i64, bool, i64)>,
    i64,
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
        let mut undo = AutoUndo(alloc::vec::Vec::new(), last_id);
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
    ) -> Result<crate::QueryResult, crate::EngineError> {
        let outer = self.sess_mut().mysql_auto_undo.take();
        let done = self.exec_insert_inner(stmt);
        let undo = core::mem::replace(&mut self.sess_mut().mysql_auto_undo, outer);
        if let (Err(e), Some(undo)) = (&done, undo) {
            self.give_back_mysql_auto(e, undo);
        }
        done
    }

    /// `rows` of the statement were begun: past the first, the values are
    /// taken for good. Hands `e` through.
    pub(super) fn mysql_rows_begun<E>(&mut self, rows: usize, e: E) -> E {
        if rows > 1 {
            self.sess_mut().mysql_auto_undo = None;
        }
        e
    }

    /// The INSERT that reserved `undo` failed: unless a duplicate key
    /// refused it, the counters go back to where they stood, each only if
    /// nothing drew past the reservation meanwhile.
    fn give_back_mysql_auto(&mut self, e: &crate::EngineError, undo: AutoUndo) {
        (self.sess().last_insert_id).store(undo.1, core::sync::atomic::Ordering::Relaxed);
        let (code, msg) = crate::sqlstate::error_to_wire(e);
        if code == "23505" || msg.starts_with("Duplicate entry '") {
            return;
        }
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
