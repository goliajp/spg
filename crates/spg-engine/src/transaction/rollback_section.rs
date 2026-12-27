//! 9.2.0 — where a ROLLBACK runs.
//!
//! Ending a transaction uncommitted writes the committed database only to
//! take back what the transaction put there: rows its versions stamped in
//! the committed tables, counters it moved on its copy, sequences it
//! restarted. Everything else it ends — its state, its writer versions'
//! status, its row and table locks — lives in the shared registries. So a
//! transaction that put nothing there ends next to readers, and one that
//! only stamped rows ends in a row section over the tables it stamped.
//! Running every ROLLBACK alone made `BEGIN; SELECT 1; ROLLBACK` wait for
//! any long read, and every statement after it wait behind the ROLLBACK.
//!
//! A transaction the host already logs as statements still ends alone: its
//! ROLLBACK record must be in the log before a transaction it releases
//! logs a write that depended on the release.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Catalog;

use crate::{Engine, EngineError, TxId};

impl Engine {
    /// Whether this connection's ROLLBACK may run in the section it is in;
    /// where to run it again if not. Outside a transaction it is a no-op
    /// that fits anywhere.
    ///
    /// # Errors
    /// `NeedsRowSection` with the tables it takes rows back from,
    /// `NeedsWriteSection` when it writes more than rows.
    pub(crate) fn rollback_fits_here(&self) -> Result<(), EngineError> {
        if self.world.can_write_committed() {
            return Ok(());
        }
        let Some((tx, st)) =
            (self.own_open_tx()).and_then(|t| Some((t, self.tx_catalogs.get(&t)?)))
        else {
            return Ok(());
        };
        if (st.row_redo_settled && !st.row_redo)
            || !st.sequence_undo.is_empty()
            || self.sess().copy_hold.is_some()
            || (!st.in_place && copy_moves_counters(&st.copy.catalog, &st.copy.aligned))
        {
            return Err(EngineError::NeedsWriteSection);
        }
        let written = self.tables_taken_back(tx);
        if self.may_write_tables(&written) {
            Ok(())
        } else if self.world.is_shared() {
            Err(EngineError::NeedsRowSection(written))
        } else {
            Err(EngineError::NeedsWriteSection)
        }
    }

    /// The catalog keys of the committed tables rows of `tx` are stamped
    /// in: its own version's and its in-place savepoints'.
    fn tables_taken_back(&self, tx: TxId) -> Vec<String> {
        let Some(st) = self.tx_catalogs.get(&tx).filter(|s| s.stamped_world) else {
            return Vec::new();
        };
        let versions: Vec<u64> = (self.tx_writer_versions.get(&tx).copied())
            .into_iter()
            .chain(st.place_savepoints.iter().map(|(_, v)| *v))
            .collect();
        (self.world.catalog.iter_tables())
            .filter(|t| versions.iter().any(|&v| t.wrote_as(v)))
            .map(|t| t.schema().name.clone())
            .collect()
    }

    /// Whether this section may change the rows of `tables`.
    fn may_write_tables(&self, tables: &[String]) -> bool {
        tables.is_empty()
            || self.world.can_write_committed()
            || (self.world.latched_tables().or(self.alone_rows.as_deref()))
                .is_some_and(|l| tables.iter().all(|t| l.contains(t)))
    }

    /// 9.2.0 (N4) — end transaction `tx_id` without committing: its state
    /// goes, and every writer version it wrote under (its own and its open
    /// savepoints') is taken back and marked aborted, its row locks and
    /// claimed keys released. An in-place transaction's rows are in the
    /// committed tables, so taking them back writes there: where that
    /// cannot happen now (a read section), the transaction is marked failed
    /// instead, and the ROLLBACK or COMMIT that ends it takes them back.
    pub(crate) fn abandon_tx(&mut self, tx_id: TxId) {
        let in_place = self
            .tx_catalogs
            .get(&tx_id)
            .is_some_and(|s| s.stamped_world);
        if in_place && !self.world.can_write_committed() {
            if let Some(st) = self.tx_catalogs.get_mut(&tx_id) {
                st.aborted = true;
            }
            return;
        }
        self.take_back_tx(tx_id);
    }

    /// The COMMIT of `tx_id` is refused, which ends the transaction as its
    /// ROLLBACK would: that one, sent next, finds nothing open.
    pub(crate) fn refuse_commit(&mut self, tx_id: TxId) {
        self.abandon_tx(tx_id);
        self.rollback_tx_gucs(tx_id);
        self.cursors_on_rollback();
    }

    /// [`Self::abandon_tx`] where the rows it takes back may be written:
    /// alone, or (a ROLLBACK that [`Self::rollback_fits_here`]) in a row
    /// section over them or next to readers when there are none.
    pub(crate) fn take_back_tx(&mut self, tx_id: TxId) {
        let in_place = self
            .tx_catalogs
            .get(&tx_id)
            .is_some_and(|s| s.stamped_world);
        let subs: Vec<u64> = self
            .remove_tx_state(tx_id)
            .map(|s| s.place_savepoints.into_iter().map(|(_, v)| v).collect())
            .unwrap_or_default();
        if let Some(v) = self.tx_writer_versions.remove(&tx_id) {
            let all: Vec<u64> = core::iter::once(v).chain(subs).collect();
            if in_place {
                for &x in &all {
                    self.undo_version_in_world(x);
                }
            }
            for &x in &all {
                self.abort_writer_version(x);
                self.release_tx_locks(x);
            }
        }
        // 9.2.0 — and its table locks.
        self.release_session_table_locks();
    }
}

/// Whether throwing away a transaction's copy `mine`, which began as
/// `start`, moves a counter of the committed catalog (`carry_counters`):
/// it drew from a sequence, or wrote a table whose auto-increment counter
/// may have moved with it.
fn copy_moves_counters(mine: &Catalog, start: &Catalog) -> bool {
    // a small registry is held inline, never shared, so compare values
    !(mine.same_sequences(start) || mine.sequences_all() == start.sequences_all())
        || !mine.dirty_tables().is_empty()
}
