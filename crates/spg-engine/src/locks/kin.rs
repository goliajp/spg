//! The writer versions of one transaction never block each other.
//!
//! A transaction writes under more than one version: its own, one for each
//! savepoint it opened while writing in place, and one for a statement that
//! reads as of its start while it writes (`read_view`). PostgreSQL never
//! makes a transaction wait for a row lock it or one of its subtransactions
//! holds: after `SELECT … FOR UPDATE`, an `UPDATE … RETURNING f(n)` of the
//! same row, or an `UPDATE` after a `SAVEPOINT`, goes ahead at once. Here a
//! request names the other versions of its transaction (`kin`), whose locks
//! are no conflict; and what a statement's own version held passes to the
//! version it is part of when it ends before that one, which releases it.

use alloc::vec::Vec;

use spg_storage::row_header::{RelId, RowId};

use super::{LockMode, LockOutcome, LockTable, WaitPolicy};

impl LockTable {
    /// [`LockTable::acquire`] for a version whose transaction also writes
    /// under `kin`: a lock held under one of those is not in the way.
    pub fn acquire_among(
        &mut self,
        rel: RelId,
        row: RowId,
        mode: LockMode,
        version: u64,
        policy: WaitPolicy,
        kin: &[u64],
    ) -> LockOutcome {
        let entry = self.entries.entry((rel, row)).or_default();
        let mut blockers: Vec<u64> = Vec::new();
        for &(hv, hmode) in &entry.holders {
            if hv != version
                && !kin.contains(&hv)
                && hmode.conflicts_with(mode)
                && !blockers.contains(&hv)
            {
                blockers.push(hv);
            }
        }
        if blockers.is_empty() {
            if !entry
                .holders
                .iter()
                .any(|&(hv, hm)| hv == version && hm == mode)
            {
                entry.holders.push((version, mode));
            }
            // A previously-parked waiter that now gets in drops its
            // wait edges; its wait is over only if it waited on this row,
            // not on one a later step of the same statement still wants.
            let waited_here = entry.waiters.contains(&version);
            entry.waiters.retain(|&w| w != version);
            self.wait_for.remove(&version);
            if waited_here {
                self.wait_order.remove(&version);
            }
            return LockOutcome::Granted;
        }
        match policy {
            WaitPolicy::NoWait => LockOutcome::NotAvailable,
            WaitPolicy::SkipLocked => LockOutcome::Skip,
            WaitPolicy::Wait => {
                if !entry.waiters.contains(&version) {
                    entry.waiters.push(version);
                }
                self.start_waiting(version);
                let edges = self.wait_for.entry(version).or_default();
                for &b in &blockers {
                    edges.insert(b);
                }
                if let Some(cycle) = self.find_cycle(version) {
                    let victim = self.longest_waiting(cycle, version);
                    crate::lock_waits::note_release(); // wakes a parked victim
                    return LockOutcome::Deadlock { victim };
                }
                LockOutcome::WouldBlock { on: blockers }
            }
        }
    }

    /// Version `from` ends inside `to`, which lives on: the locks taken
    /// under `from` are held under `to` from now on, a transaction waiting
    /// for `from` waits for `to`, and `from` itself waits no more.
    pub fn hand_over(&mut self, from: u64, to: u64) {
        self.entries.retain(|_, e| {
            e.waiters.retain(|&w| w != from);
            for h in &mut e.holders {
                if h.0 == from {
                    h.0 = to;
                }
            }
            let mut seen: Vec<(u64, LockMode)> = Vec::with_capacity(e.holders.len());
            e.holders.retain(|h| {
                let first = !seen.contains(h);
                seen.push(*h);
                first
            });
            !(e.holders.is_empty() && e.waiters.is_empty())
        });
        for e in self.relations.values_mut() {
            for h in &mut e.granted {
                if h.version == from {
                    h.version = to;
                }
            }
        }
        self.stop_waiting(from);
        for edges in self.wait_for.values_mut() {
            if edges.remove(&from) {
                edges.insert(to);
            }
        }
        if let Some(edges) = self.wait_for.get_mut(&to) {
            edges.remove(&to);
        }
    }
}

impl crate::Engine {
    /// The writer versions of the calling statement's transaction: its own
    /// and those of the savepoints and statements it writes under; empty
    /// outside one.
    pub(crate) fn lock_kin(&self) -> Vec<u64> {
        let Some(tx) = self.current_tx else {
            return Vec::new();
        };
        let Some(&own) = self.tx_writer_versions.get(&tx) else {
            return Vec::new();
        };
        let subs = self.tx_catalogs.get(&tx).map(|st| &st.place_savepoints);
        core::iter::once(own)
            .chain(subs.into_iter().flatten().map(|(_, v)| *v))
            .collect()
    }

    /// v7.37.15 (Phase C.4) — acquire a tuple lock on a stable `(RelId, RowId)` for writer
    /// `version`. The in-place write path (C.3) calls this before stamping xmax; `SELECT ... FOR
    /// UPDATE` wires here via the parser's lock-strength clause (C.4). Returns the
    /// [`LockOutcome`] the caller acts on (grant / park / skip / fail / deadlock-abort).
    pub fn acquire_row_lock(
        &mut self,
        rel: RelId,
        row: RowId,
        mode: LockMode,
        version: u64,
        policy: WaitPolicy,
    ) -> LockOutcome {
        let kin = self.lock_kin();
        let outcome =
            (self.shared.locks.lock()).acquire_among(rel, row, mode, version, policy, &kin);
        match &outcome {
            LockOutcome::WouldBlock { on } => {
                self.note_locking_read_wait(on, Some((rel, row, mode)), version);
            }
            LockOutcome::Deadlock { victim } if *victim != version => {
                self.note_locking_read_wait(&[], Some((rel, row, mode)), version);
            }
            _ => {}
        }
        outcome
    }
}
