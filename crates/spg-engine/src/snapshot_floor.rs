//! What keeps a row version from the vacuum: the oldest version a reader or
//! a writer may still see it by.
//!
//! A snapshot sees a version whose `xmax` was in flight as the snapshot was
//! taken, however long that writer has committed since. So a snapshot that
//! outlives the statement that took it holds the floor at its
//! `oldest_active`, in `TxVersions::held`, until its transaction ends. A
//! cursor a routine opens outside a transaction has none to end: this
//! session's floor counts it for as long as it is open. What the running
//! statement reads by, this session's floor counts until the statement ends.
//!
//! Three things are each one critical section of `tx_versions`: handing out
//! a writer version and entering it, building a kept snapshot and entering
//! it, and reading the floor. A floor once read therefore stands: whatever
//! is kept later needs no version below it.

use spg_storage::row_header::current_version;
use spg_storage::snapshot::{InProgressSet, Snapshot};

use crate::shared::TxVersions;
use crate::{Engine, TxId};

#[cfg(test)]
mod tests;

/// `tx` holds the floor at `floor`, or lower when it did already.
fn hold(versions: &mut TxVersions, tx: TxId, floor: u64) {
    let held = versions.held.entry(tx).or_insert(floor);
    *held = floor.min(*held);
}

impl Engine {
    /// v7.37.15 (Phase D) — the conservative vacuum floor: the smallest
    /// version any live reader could still resolve as visible. A
    /// tombstone with `xmax < this` is dead to every reader — current
    /// and future — so it is safe to reclaim.
    ///
    /// Computed as the **minimum** of:
    ///   * `current_version()` — a *fresh* reader's floor: any new
    ///     snapshot is taken at (or after) the live cursor and sees
    ///     every delete stamped at or below it, so nothing below the
    ///     cursor can be resurrected by a future reader;
    ///   * `min(active_writer_versions)` — an in-flight writer reads at
    ///     its own version and can still see rows deleted *after* it;
    ///   * `min(held)` — a snapshot kept past its statement (REPEATABLE
    ///     READ, SERIALIZABLE, a cursor, an export) can still see rows
    ///     deleted by the writers in flight when it was taken;
    ///   * the same of the view the running statement reads by, and of the
    ///     cursors this session has open, which a routine's own writes may
    ///     vacuum beside;
    ///   * the first snapshot the running statement built, while a statement's
    ///     frame is open; a handle outside any frame (a part's engine) is
    ///     counted by its pinned view alone;
    ///   * the floor each statement waiting to run again started waiting at.
    ///
    /// Any live reader drags the floor down: conservative on purpose.
    #[must_use]
    pub fn vacuum_oldest_active(&self) -> u64 {
        let mut floor = {
            let versions = self.shared.tx_versions.lock();
            // the map is ordered, so its first key is the minimum
            let writer = versions.active.keys().next();
            let floors = versions.held.values().chain(writer);
            floors.fold(current_version(), |a, b| a.min(*b))
        };
        if let Some(view) = &self.stmt_read_view {
            floor = floor.min(view.oldest_active);
        }
        floor = floor.min(self.statement_floor());
        for cursor in self.sess().cursors.values() {
            if let Some(scan) = &cursor.lazy {
                floor = floor.min(scan.snapshot.oldest_active);
            }
        }
        floor.min(self.epq_floor().unwrap_or(floor))
    }

    /// The view the running statement reads by, unless a volatile routine
    /// it calls reads what is there now.
    pub(crate) fn pinned_view(&self) -> Option<&Snapshot> {
        let calls = &self.stmt.volatile_calls;
        let latest = calls.load(core::sync::atomic::Ordering::Relaxed) != 0;
        self.stmt_read_view.as_ref().filter(|_| !latest)
    }

    /// The snapshot of now, entered as `keeper`'s when there is one.
    pub(crate) fn fresh_snapshot(&self, keeper: Option<TxId>) -> Snapshot {
        // the transaction's writer version, to see its own rows (autocommit: 0)
        let reader_tx_id = self
            .current_tx
            .and_then(|t| self.tx_writer_versions.get(&t).copied())
            .unwrap_or(0);
        let mut versions = self.shared.tx_versions.lock();
        let version = current_version();
        let sorted: alloc::vec::Vec<u64> = versions.active.keys().copied().collect();
        let aborted = versions.aborted.clone();
        let oldest = *sorted.first().unwrap_or(&version);
        if let Some(tx) = keeper {
            hold(&mut versions, tx, oldest);
        }
        drop(versions);
        self.note_read_by(oldest);
        let in_progress = InProgressSet::from_sorted(sorted);
        let mut snap =
            Snapshot::new(version, in_progress, oldest, reader_tx_id).with_aborted(aborted);
        snap.own_also = self.own_savepoint_versions();
        snap
    }

    /// [`Self::current_snapshot`] for open transaction `tx` to keep past the
    /// statement. Its caller sees to the release: by `TxState::holds_floor`,
    /// or by the export the end of the transaction forgets.
    pub(crate) fn kept_snapshot(&self, tx: TxId) -> Snapshot {
        if let Some(view) = self.pinned_view() {
            self.hold_floor(tx, view.oldest_active);
            return self.current_snapshot();
        }
        let state = self.tx_catalogs.get(&tx);
        if state.is_some_and(|st| st.cached_snapshot.is_some()) {
            return self.current_snapshot();
        }
        self.with_locked_out(self.fresh_snapshot(Some(tx)))
    }

    /// The snapshot a cursor of open transaction `tx` reads by. The floor is
    /// held until the transaction ends, not until CLOSE.
    pub(crate) fn snapshot_for_cursor(&mut self, tx: TxId) -> Snapshot {
        // a pinned view is older than the floors read since, but no other
        // connection committed or vacuumed beside a statement that calls a
        // routine, and only a routine opens a cursor under one
        debug_assert!(
            self.pinned_view().is_none()
                || matches!(
                    self.world,
                    crate::world::WorldRef::Owned(_) | crate::world::WorldRef::Exclusive(_)
                )
        );
        let snapshot = self.kept_snapshot(tx);
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            st.holds_floor = true;
        }
        snapshot
    }

    pub(crate) fn hold_floor(&self, tx: TxId, floor: u64) {
        hold(&mut self.shared.tx_versions.lock(), tx, floor);
    }

    pub(crate) fn release_floor(&self, tx: TxId) {
        self.shared.tx_versions.lock().held.remove(&tx);
    }
}
