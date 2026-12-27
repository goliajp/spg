//! The frame of a statement a host runs: what has to wait for its end.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use spg_storage::{Catalog, Table};

use crate::spg_admin::AUTOVACUUM_FIRE_COUNT;
use crate::{Engine, EngineError, TxId};

/// The statement this handle runs, when `depth` is above 0.
#[derive(Debug)]
pub(crate) struct StmtFrame {
    /// How many statement entries are open, one inside another.
    pub(crate) depth: u32,
    /// The catalog keys of the tables to vacuum when the outermost one has
    /// succeeded: by then a name may mean another table.
    pub(crate) due: Vec<String>,
    /// How many VOLATILE function calls are running: they read what the
    /// statement has written so far, not `Engine::stmt_read_view`.
    pub(crate) volatile_calls: AtomicU32,
    /// The `oldest_active` of the first snapshot the statement built, below
    /// which none of its snapshots needs a version; `u64::MAX`: none yet.
    pub(crate) floor: AtomicU64,
}

impl Default for StmtFrame {
    fn default() -> Self {
        Self {
            depth: 0,
            due: Vec::new(),
            volatile_calls: AtomicU32::new(0),
            floor: AtomicU64::new(u64::MAX),
        }
    }
}

impl Engine {
    /// The firewall every statement entry runs under: with `std`, a panic
    /// becomes [`EngineError::Internal`]. Every uncommitted write is in the transaction's shadow
    /// catalog, so dropping the shadow is the whole rollback, for the read-only prepared paths too.
    pub(super) fn catch_stmt_panic<T>(
        &mut self,
        run: impl FnOnce(&mut Self) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        #[cfg(feature = "std")]
        let (depths, entry) = (self.body_depths(), self.locals_entry());
        let outer = self.enter_statement();
        let framed = |e: &mut Self| {
            let out = run(e);
            e.leave_statement(outer, out.is_ok());
            out
        };
        #[cfg(not(feature = "std"))]
        return framed(self);
        #[cfg(feature = "std")]
        {
            extern crate std;
            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| framed(self)));
            caught.unwrap_or_else(|payload| {
                self.unwind_statement(outer);
                // the panic unwound past every `?`: drop the tx's shadow (an autocommit statement
                // may have none yet), end what the bodies it left were in the middle of
                let tx_id = self.current_tx.unwrap_or(crate::IMPLICIT_TX);
                self.discard_tx_on_panic(tx_id);
                self.end_transaction_locals(Some(entry), true);
                self.set_body_depths(depths);
                Err(super::panic_payload::panic_payload_to_engine_error(
                    payload.as_ref(),
                ))
            })
        }
    }

    /// The depth before, for [`Self::leave_statement`].
    fn enter_statement(&mut self) -> u32 {
        let outer = self.stmt.depth;
        self.stmt.depth = outer + 1;
        outer
    }

    fn leave_statement(&mut self, outer: u32, ok: bool) {
        self.stmt.depth = outer;
        if outer != 0 {
            return;
        }
        // first: the vacuums below take what the statement itself replaced
        *self.stmt.floor.get_mut() = u64::MAX;
        let due = core::mem::take(&mut self.stmt.due);
        if ok {
            for key in &due {
                self.vacuum_due_table(key);
            }
        }
    }

    /// [`Self::leave_statement`] for the frames a panic unwound.
    #[cfg(feature = "std")]
    fn unwind_statement(&mut self, outer: u32) {
        self.stmt.depth = outer;
        if outer == 0 {
            self.end_notice_pass(true, false);
            self.stmt.due.clear();
            *self.stmt.floor.get_mut() = u64::MAX;
            self.stmt_read_view = None;
            *self.stmt.volatile_calls.get_mut() = 0;
        }
    }

    /// End what a caught panic was in the middle of: transaction `tx_id`,
    /// or the autocommit statement, with the cursors it opened. The
    /// committed catalog holds none of it.
    #[cfg(feature = "std")]
    fn discard_tx_on_panic(&mut self, tx_id: TxId) {
        self.abandon_tx(tx_id);
        self.cursors_on_rollback();
        self.stmt_writer_version = None;
        self.select_reads = None;
    }

    /// The running statement reads by a snapshot with this `oldest_active`.
    /// Outside a statement nothing would ever end the note.
    pub(crate) fn note_read_by(&self, oldest_active: u64) {
        if self.stmt.depth > 0 {
            self.stmt.floor.fetch_min(oldest_active, Ordering::Relaxed);
        }
    }

    pub(crate) fn statement_floor(&self) -> u64 {
        self.stmt.floor.load(Ordering::Relaxed)
    }

    /// Called as an in-place write of `table_name` ends: past the threshold
    /// the table is vacuumed, inside a statement once that has succeeded.
    pub(crate) fn maybe_autovacuum(&mut self, table_name: &str) {
        let Some(key) = self.vacuum_is_due(|c| c.get(table_name)) else {
            return;
        };
        // a vacuum moves rows, and the statement around this write may hold
        // positions of them, or read by a snapshot the floor does not count
        if self.stmt.depth == 0 {
            self.vacuum_due_table(&key);
        } else if !self.stmt.due.contains(&key) {
            self.stmt.due.push(key);
        }
    }

    /// The catalog key of the table `find` gives, when it is to be vacuumed:
    /// autovacuum is on and this handle's to run (not a background
    /// worker's), the write was not in a transaction block, whose rows the
    /// committed table's meter does not show yet, and the dead rows are
    /// `>= 1000` (small tables do not thrash) and a quarter of the live ones.
    fn vacuum_is_due(&self, find: impl FnOnce(&Catalog) -> Option<&Table>) -> Option<String> {
        // not `current_tx.is_some()`: an autocommit statement has a marker there
        let in_explicit_tx = self
            .current_tx
            .is_some_and(|t| self.tx_catalogs.contains_key(&t));
        if !self.autovacuum || !self.autovacuum_inline || !self.mvcc_inplace || in_explicit_tx {
            return None;
        }
        let t = find(&self.world.catalog)?;
        let dead = t.dead_rows();
        let live = (t.row_count() as u64).saturating_sub(dead);
        (dead >= 1000 && dead * 4 >= live).then(|| t.schema().name.clone())
    }

    fn vacuum_due_table(&mut self, key: &str) {
        if self.vacuum_is_due(|c| c.get_by_key(key)).is_none() {
            return;
        }
        let oldest_active = self.vacuum_oldest_active();
        // no clock (an embedded engine) leaves last_autovacuum NULL
        let now_us = self.clock.map(|f| f());
        if let Some(t) = self.world.catalog.get_by_key_mut(key) {
            let report = t.vacuum(oldest_active, false);
            crate::rel_estimates::measure_vacuumed(t, report.rows_reclaimed > 0);
            crate::bump_counter!(AUTOVACUUM_FIRE_COUNT);
        }
        self.note_the_base_was_vacuumed(1);
        self.note_vacuum(key, now_us.unwrap_or(0), 0, true);
    }
}
