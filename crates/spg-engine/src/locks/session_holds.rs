//! What other sessions see of the table locks, and the locks a session
//! holds past its statements and transactions (MySQL's `LOCK TABLES`).

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::TableLockMode;
use spg_storage::row_header::RelId;

use super::{LockTable, RelLock, RelLockRow, rel_modes_conflict};

impl LockTable {
    /// 9.2.0 — every table lock, held or asked for, for `pg_locks`.
    #[must_use]
    pub fn enumerate_relations(&self) -> Vec<RelLockRow> {
        let mut out = Vec::new();
        for (&rel, e) in &self.relations {
            for (l, granted) in e
                .granted
                .iter()
                .map(|h| (h, true))
                .chain(e.queue.iter().map(|q| (q, false)))
            {
                out.push(RelLockRow {
                    rel,
                    owner: l.owner,
                    version: l.version,
                    mode: l.mode,
                    granted,
                    since_us: l.since_us,
                });
            }
        }
        out
    }

    /// 9.2.0 — session `owner`'s requests began to wait at `now`, unless
    /// they already had.
    pub fn mark_relation_wait(&mut self, owner: u32, now: Option<i64>) {
        for e in self.relations.values_mut() {
            for q in &mut e.queue {
                if q.owner == owner && q.since_us.is_none() {
                    q.since_us = now;
                }
            }
        }
    }

    /// 9.2.0 — the sessions a table-lock request of `owner` waits behind:
    /// those holding a conflicting mode, and those asking for one ahead of it in the queue — what
    /// `pg_blocking_pids` counts, and the same question [`Self::acquire_relation`] asks.
    #[must_use]
    pub fn relation_blockers_of(&self, owner: u32) -> Vec<u32> {
        let mut out = Vec::new();
        for e in self.relations.values() {
            let Some(at) = e.queue.iter().position(|q| q.owner == owner) else {
                continue;
            };
            let mode = e.queue[at].mode;
            let holds_any = e.granted.iter().any(|h| h.owner == owner);
            let ahead: &[RelLock] = if holds_any { &[] } else { &e.queue[..at] };
            for l in e.granted.iter().chain(ahead) {
                if l.owner != owner && rel_modes_conflict(l.mode, mode) && !out.contains(&l.owner) {
                    out.push(l.owner);
                }
            }
        }
        out
    }

    /// 9.2.0 — session `owner`'s granted `mode` on `rel` is held until
    /// [`Self::release_holds_of`].
    pub fn hold_relation(&mut self, rel: RelId, mode: TableLockMode, owner: u32) {
        let held = (self.relations.get_mut(&rel).into_iter())
            .flat_map(|e| e.granted.iter_mut())
            .find(|h| h.owner == owner && h.mode == mode);
        if let Some(h) = held {
            h.held = true;
        }
    }

    /// 9.2.0 — session `owner` holds `view` (by its catalog name) until
    /// [`Self::release_holds_of`], for writing or not.
    pub fn hold_view(&mut self, owner: u32, view: String, write: bool) {
        self.held_views.push((owner, view, write));
    }

    /// 9.2.0 — the locks session `owner` holds past its statements.
    #[must_use]
    pub fn holds_of(&self, owner: u32) -> Vec<(RelId, TableLockMode)> {
        let mut out = Vec::new();
        for (&rel, e) in &self.relations {
            for h in e.granted.iter().filter(|h| h.held && h.owner == owner) {
                out.push((rel, h.mode));
            }
        }
        out
    }

    /// 9.2.0 — the views session `owner` holds, each with whether for writing.
    #[must_use]
    pub fn held_views_of(&self, owner: u32) -> Vec<(String, bool)> {
        (self.held_views.iter())
            .filter(|(o, _, _)| *o == owner)
            .map(|(_, v, w)| (v.clone(), *w))
            .collect()
    }

    /// 9.2.0 — does session `owner` hold anything past its statements?
    #[must_use]
    pub fn holds_any(&self, owner: u32) -> bool {
        self.held_views.iter().any(|(o, _, _)| *o == owner)
            || (self.relations.values())
                .any(|e| e.granted.iter().any(|h| h.held && h.owner == owner))
    }

    /// 9.2.0 — the locks session `owner` holds past its statements are known to the wait-for
    /// graph by `version`, the identity it now waits under: a cycle through one of them and the
    /// session's wait closes, where under the version of the statement that took it, which never
    /// waits again, it never would.
    pub fn rekey_holds(&mut self, owner: u32, version: u64) {
        for e in self.relations.values_mut() {
            for h in e.granted.iter_mut().filter(|h| h.held && h.owner == owner) {
                h.version = version;
            }
        }
    }

    /// 9.2.0 — session `owner`, replaying a log, does not wait in the queue, where clients would
    /// wait behind it: it asks again. Only a request that closes a cycle stays, for the client in
    /// it to find.
    pub(crate) fn step_back(&mut self, owner: u32, version: u64, in_tx: bool) {
        self.stop_waiting(version);
        if in_tx {
            self.withdraw_relation_requests(owner);
        } else {
            self.release_relations_of(owner);
        }
    }

    /// 9.2.0 — session `owner` gives up the locks it holds past its statements.
    pub fn release_holds_of(&mut self, owner: u32) {
        self.held_views.retain(|(o, _, _)| *o != owner);
        let freed = self.drop_relation_locks(|h| !(h.held && h.owner == owner), |_| true);
        crate::lock_waits::note_release_if(freed);
    }

    /// Drop the granted table locks and the queued requests the two tests
    /// reject; whether a request still queued behind them may get its lock
    /// now. Every table lock wait is a queued request, so a table nobody
    /// queues for wakes no one.
    pub(super) fn drop_relation_locks(
        &mut self,
        keep_granted: impl Fn(&RelLock) -> bool,
        keep_queued: impl Fn(&RelLock) -> bool,
    ) -> bool {
        let mut freed = false;
        self.relations.retain(|_, e| {
            let n = e.granted.len() + e.queue.len();
            e.granted.retain(&keep_granted);
            e.queue.retain(&keep_queued);
            freed |= !e.queue.is_empty() && e.granted.len() + e.queue.len() != n;
            !(e.granted.is_empty() && e.queue.is_empty())
        });
        freed
    }
}

#[cfg(test)]
mod tests {
    use super::super::{LockOutcome, WaitPolicy};
    use super::*;

    const W: WaitPolicy = WaitPolicy::Wait;

    /// Session 1 holds `READ` on table 1 (taken under version 10) and waits for session 2's table
    /// 2; session 2 waits for table 1: a deadlock, though session 1's wait is under version 11.
    #[test]
    fn a_cycle_through_a_held_lock_is_a_deadlock() {
        let (t1, t2) = (RelId(1), RelId(2));
        let mut l = LockTable::new();
        let granted = |o| matches!(o, LockOutcome::Granted);
        assert!(granted(l.acquire_relation(
            t1,
            TableLockMode::Share,
            1,
            10,
            W
        )));
        l.hold_relation(t1, TableLockMode::Share, 1);
        l.release_all(10);
        assert!(granted(l.acquire_relation(
            t2,
            TableLockMode::RowExclusive,
            2,
            20,
            W
        )));
        let row_ex = TableLockMode::RowExclusive;
        assert!(matches!(
            l.acquire_relation(t1, row_ex, 2, 20, W),
            LockOutcome::WouldBlock { .. }
        ));
        let excl = TableLockMode::AccessExclusive;
        assert!(matches!(
            l.acquire_relation(t2, excl, 1, 11, W),
            LockOutcome::WouldBlock { .. }
        ));
        // session 2 tries again
        let again = l.acquire_relation(t1, row_ex, 2, 20, W);
        assert!(matches!(again, LockOutcome::Deadlock { .. }), "{again:?}");
    }
}
