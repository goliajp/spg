//! What other sessions see of the table locks, and the locks a session
//! holds past its statements and transactions (MySQL's `LOCK TABLES`).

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
    /// [`Self::release_holds_of`]; false when it holds no such lock.
    pub fn hold_relation(&mut self, rel: RelId, mode: TableLockMode, owner: u32) -> bool {
        let Some(e) = self.relations.get_mut(&rel) else {
            return false;
        };
        let Some(h) = (e.granted.iter_mut()).find(|h| h.owner == owner && h.mode == mode) else {
            return false;
        };
        h.held = true;
        true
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

    /// 9.2.0 — session `owner` gives up the locks it holds past its statements.
    pub fn release_holds_of(&mut self, owner: u32) {
        self.relations.retain(|_, e| {
            e.granted.retain(|h| !(h.held && h.owner == owner));
            !(e.granted.is_empty() && e.queue.is_empty())
        });
    }
}
