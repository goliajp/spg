//! v7.37.15 (Phase C.4) — row-level lock table, the four PG tuple-lock
//! modes, and wait-for deadlock detection.
//!
//! ## Why this exists
//!
//! Phase C's in-place write path (C.3) lets concurrent transactions update / delete different rows
//! without blocking. But two writers that touch the SAME row must serialise, and a `SELECT ... FOR
//! UPDATE` must be able to reserve rows ahead of the write. This module is the lock table that
//! arbitrates: it keys locks on the stable `(RelId, RowId)` identity (Phase C.1) so a held lock
//! keeps naming the same row across concurrent compaction.
//!
//! ## Additive at this commit
//!
//! Pure `no_std` logic with no consumer yet: the write path (C.3/C.4) calls `acquire` /
//! `release_all`, and the host (`spg-server`, thread-per-connection) parks a waiting thread behind
//! a `Parker` informed by [`LockOutcome::WouldBlock`]. The engine core only records the wait-for
//! edges and runs the cycle detector — keeping it `no_std` (no thread primitives leak into the
//! core). Under today's single external engine lock the table is mutated serially; the sharded
//! lock-free version is Phase C.5.
//!
//! ## The four modes and their conflicts
//!
//! Mirrors PG's tuple-lock strengths (weakest → strongest): `KeyShare < Share < NoKeyUpdate <
//! Exclusive`. The load-bearing compatibility is `KeyShare ∥ NoKeyUpdate`: an FK existence check
//! (`FOR KEY SHARE`) runs concurrently with a non-key `UPDATE` (`NoKeyUpdate`) on the same parent
//! row — a real concurrency win we match, not a coincidence.

extern crate alloc;

mod correlated;
mod find;
mod kin;
mod merge;
mod nested;
mod prepass;
mod relations;
mod session_holds;
mod validate;
mod wait_order;

pub(crate) use find::nested_locking_strength;

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use spg_sql::ast::TableLockMode;
use spg_storage::row_header::{RelId, RowId};

use wait_order::{WaitEdges, WaitKind};

/// 9.2.0 — the modes `requested` cannot be granted beside, as a bit per
/// mode (weakest = bit 0), PostgreSQL's table-level conflict table.
const fn rel_conflict_mask(requested: TableLockMode) -> u8 {
    match requested {
        TableLockMode::AccessShare => 0b1000_0000,
        TableLockMode::RowShare => 0b1100_0000,
        TableLockMode::RowExclusive => 0b1111_0000,
        TableLockMode::ShareUpdateExclusive => 0b1111_1000,
        TableLockMode::Share => 0b1110_1100,
        TableLockMode::ShareRowExclusive => 0b1111_1100,
        TableLockMode::Exclusive => 0b1111_1110,
        TableLockMode::AccessExclusive => 0b1111_1111,
    }
}

/// 9.2.0 — may `held` and `requested` not be held on one table at once?
#[must_use]
pub const fn rel_modes_conflict(held: TableLockMode, requested: TableLockMode) -> bool {
    rel_conflict_mask(requested) & (1u8 << (held as u8)) != 0
}

/// 9.2.0 — a table-level mode that blocks a plain write (and so also a
/// plain read, which only `AccessExclusive` blocks): while none is held or
/// waited for, a statement outside a transaction takes no table lock.
#[must_use]
pub const fn rel_mode_is_strong(mode: TableLockMode) -> bool {
    rel_modes_conflict(mode, TableLockMode::RowExclusive)
}

/// 9.2.0 — one table-level lock, held or asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RelLock {
    /// The session: a session's own locks never conflict with each other,
    /// and its place in a queue survives the retries of one statement.
    owner: u32,
    /// The writer version it was taken under, released with it, and the
    /// node the wait-for graph knows it by.
    version: u64,
    mode: TableLockMode,
    /// A request's: when it began to wait (the host's clock), kept across
    /// the retries it keeps its place through.
    since_us: Option<i64>,
    /// Held by the session past its statements and transactions (MySQL's
    /// `LOCK TABLES`), until [`LockTable::release_holds_of`].
    held: bool,
}

/// 9.2.0 — a table lock as `pg_locks` lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelLockRow {
    pub rel: RelId,
    /// The session that holds it or asks for it.
    pub owner: u32,
    pub version: u64,
    pub mode: TableLockMode,
    pub granted: bool,
    /// For a request: when it began to wait.
    pub since_us: Option<i64>,
}

/// 9.2.0 — the locks on one table: those granted, and those waiting in
/// the order they asked.
#[derive(Debug, Default, Clone)]
struct RelEntry {
    granted: Vec<RelLock>,
    queue: Vec<RelLock>,
}

/// A PG tuple-lock strength. `FOR KEY SHARE` / `FOR SHARE` / `FOR NO KEY UPDATE` / `FOR UPDATE`,
/// plus the implicit modes a write takes: a key-touching UPDATE or any DELETE takes `Exclusive`; a
/// non-key UPDATE takes `NoKeyUpdate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum LockMode {
    KeyShare,
    Share,
    NoKeyUpdate,
    Exclusive,
}

impl LockMode {
    /// PG tuple-lock conflict matrix. `held.conflicts_with(requested)` is true iff a currently-held
    /// lock in mode `self` blocks a new request in mode `requested`.
    ///
    /// ```text
    ///   held \ req  KeyShare  Share  NoKeyUpd  Excl
    ///   KeyShare       ok      ok      ok        X
    ///   Share          ok      ok      X         X
    ///   NoKeyUpdate    ok      X       X         X
    ///   Exclusive      X       X       X         X
    /// ```
    #[must_use]
    pub fn conflicts_with(self, requested: LockMode) -> bool {
        use LockMode::{Exclusive, KeyShare, NoKeyUpdate, Share};
        match self {
            KeyShare => matches!(requested, Exclusive),
            Share => matches!(requested, NoKeyUpdate | Exclusive),
            NoKeyUpdate => !matches!(requested, KeyShare),
            Exclusive => true,
        }
    }
}

/// What a caller wants to happen when the lock it requests is not
/// immediately available. Mirrors PG's `LockWaitPolicy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WaitPolicy {
    /// Block until the lock is granted (the default DML behaviour and bare `FOR UPDATE`).
    Wait,
    /// `FOR UPDATE NOWAIT` — fail immediately rather than block.
    NoWait,
    /// `FOR UPDATE SKIP LOCKED` — skip this row rather than block.
    SkipLocked,
}

/// The result of an [`LockTable::acquire`] attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LockOutcome {
    /// The lock is held by the requesting version.
    Granted,
    /// The request conflicts and the policy is `Wait`; the caller should park until one of `on`
    /// releases. The wait-for edges are already recorded, and no cycle was found.
    WouldBlock { on: Vec<u64> },
    /// `SkipLocked` policy and the row is locked — skip it.
    Skip,
    /// `NoWait` policy and the row is locked — fail the statement.
    NotAvailable,
    /// Granting the wait would close a wait-for cycle; the caller must abort transaction `victim`
    /// (the youngest in the cycle) with a deadlock error rather than park.
    Deadlock { victim: u64 },
}

#[derive(Debug, Default, Clone)]
struct LockEntry {
    /// `(version, mode)` pairs currently holding this row.
    holders: Vec<(u64, LockMode)>,
    /// Versions parked waiting for this row (in FIFO order).
    waiters: Vec<u64>,
}

/// The row-lock table. Keyed on stable `(RelId, RowId)`; carries the
/// wait-for graph used for deadlock detection.
///
/// `Clone` to match the engine's other transient concurrency state that rides on `Engine`.
#[derive(Debug, Default, Clone)]
pub struct LockTable {
    entries: BTreeMap<(RelId, RowId), LockEntry>,
    /// 9.2.0 — table-level locks.
    relations: BTreeMap<RelId, RelEntry>,
    /// 9.2.0 — the views a session holds by `LOCK TABLES` (session, view, for writing).
    held_views: Vec<(u32, alloc::string::String, bool)>,
    /// `waiter → versions it is blocked on`. Rebuilt as waits are
    /// added / released; the deadlock detector walks it.
    wait_for: BTreeMap<u64, WaitEdges>,
    /// When each waiter began to wait, as a count: a cycle aborts the one
    /// that has waited longest, as PostgreSQL's does (its first waiter's
    /// `deadlock_timeout` runs out first, and it aborts itself).
    wait_order: BTreeMap<u64, u64>,
    next_wait: u64,
}

impl LockTable {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Try to acquire `mode` on `(rel, row)` for transaction `version`. Re-locking a row this
    /// version already holds upgrades in place (idempotent for equal-or-weaker modes).
    pub fn acquire(
        &mut self,
        rel: RelId,
        row: RowId,
        mode: LockMode,
        version: u64,
        policy: WaitPolicy,
    ) -> LockOutcome {
        self.acquire_among(rel, row, mode, version, policy, &[])
    }

    /// Release every lock + wait held by `version` (transaction end: commit or abort).
    pub fn release_all(&mut self, version: u64) {
        let mut freed = false;
        self.entries.retain(|_, e| {
            let n = e.holders.len() + e.waiters.len();
            e.holders.retain(|&(hv, _)| hv != version);
            e.waiters.retain(|&w| w != version);
            freed |= e.holders.len() + e.waiters.len() != n;
            !(e.holders.is_empty() && e.waiters.is_empty())
        });
        // Table locks taken under it; a session's place in a queue is its
        // own to give up (`withdraw_relation_requests`).
        freed |= self.drop_relation_locks(|h| h.held || h.version != version, |_| true);
        self.stop_waiting(version);
        for edges in self.wait_for.values_mut() {
            edges.blockers.remove(&version);
        }
        crate::lock_waits::note_release_if(freed);
    }

    /// 9.2.0 — take `mode` on table `rel` for session `owner`, writing
    /// under `version`.
    ///
    /// Granted unless another session holds a conflicting mode, or — for a session that holds
    /// nothing on the table yet — asked for one earlier and still waits: a request that waits
    /// blocks the ones behind it, so an `ALTER TABLE` waiting for a long transaction is not
    /// overtaken forever by the writers arriving after it. A session already holding a lock on the
    /// table does not queue behind a waiter, which would otherwise wait for it.
    pub fn acquire_relation(
        &mut self,
        rel: RelId,
        mode: TableLockMode,
        owner: u32,
        version: u64,
        policy: WaitPolicy,
    ) -> LockOutcome {
        let e = self.relations.entry(rel).or_default();
        if e.granted.iter().any(|h| h.owner == owner && h.mode == mode) {
            return LockOutcome::Granted;
        }
        let holds_any = e.granted.iter().any(|h| h.owner == owner);
        let mut blockers: Vec<u64> = Vec::new();
        for h in &e.granted {
            if h.owner != owner
                && rel_modes_conflict(h.mode, mode)
                && !blockers.contains(&h.version)
            {
                blockers.push(h.version);
            }
        }
        if !holds_any {
            let ahead = e
                .queue
                .iter()
                .position(|q| q.owner == owner)
                .unwrap_or(e.queue.len());
            for q in &e.queue[..ahead] {
                if q.owner != owner
                    && rel_modes_conflict(q.mode, mode)
                    && !blockers.contains(&q.version)
                {
                    blockers.push(q.version);
                }
            }
        }
        if blockers.is_empty() {
            e.granted.push(RelLock {
                owner,
                version,
                mode,
                since_us: None,
                held: false,
            });
            // the wait ends only if it was this one: a statement takes its
            // table lock while it waits for a row
            let queued = e.queue.iter().any(|q| q.owner == owner);
            e.queue.retain(|q| q.owner != owner);
            if queued {
                self.stop_waiting(version);
            }
            return LockOutcome::Granted;
        }
        match policy {
            WaitPolicy::NoWait | WaitPolicy::SkipLocked => LockOutcome::NotAvailable,
            WaitPolicy::Wait => {
                match e.queue.iter_mut().find(|q| q.owner == owner) {
                    Some(q) => {
                        q.version = version;
                        q.mode = mode;
                    }
                    None => e.queue.push(RelLock {
                        owner,
                        version,
                        mode,
                        since_us: None,
                        held: false,
                    }),
                }
                self.rekey_holds(owner, version);
                self.wait_on_locks(version, &blockers)
            }
        }
    }

    /// 9.2.0 — every table lock of session `owner`, held or asked for:
    /// its transaction, or the statement it ran outside one, has ended. Its holds stay.
    pub fn release_relations_of(&mut self, owner: u32) {
        let freed = self.drop_relation_locks(|h| h.held || h.owner != owner, |q| q.owner != owner);
        crate::lock_waits::note_release_if(freed);
    }

    /// 9.2.0 — session `owner` stops waiting for table locks (its wait
    /// timed out or was cancelled); what it holds, it keeps.
    pub fn withdraw_relation_requests(&mut self, owner: u32) {
        let freed = self.drop_relation_locks(|_| true, |q| q.owner != owner);
        crate::lock_waits::note_release_if(freed);
    }

    /// 9.2.0 — table locks in a strong mode ([`rel_mode_is_strong`]),
    /// held or asked for.
    #[must_use]
    pub fn strong_relation_locks(&self) -> usize {
        self.relations
            .values()
            .flat_map(|e| e.granted.iter().chain(e.queue.iter()))
            .filter(|l| rel_mode_is_strong(l.mode))
            .count()
    }

    /// Number of rows with at least one holder or waiter, for `pg_locks` and tests.
    #[must_use]
    pub fn locked_row_count(&self) -> usize {
        self.entries.len()
    }

    /// 9.0.4 — every lock this table holds or is being waited on, as
    /// `(relation, row, writer version, mode, granted)`.
    ///
    /// `pg_locks` answered an empty row set from v7.37.14 — "until v7.37.15", said the comment, and
    /// v7.37.15 built this table without coming back for it. An operator watching for contention
    /// saw nothing, ever, on a server whose rows were locked.
    #[must_use]
    pub fn enumerate(&self) -> Vec<(RelId, RowId, u64, LockMode, bool)> {
        let mut out = Vec::new();
        for (&(rel, row), entry) in &self.entries {
            for &(version, mode) in &entry.holders {
                out.push((rel, row, version, mode, true));
            }
            for &version in &entry.waiters {
                // A waiter's mode is not kept per row — the wait-for graph is keyed on the version
                // — so report the strongest, which is what a waiter on a held row is blocked by.
                out.push((rel, row, version, LockMode::Exclusive, false));
            }
        }
        out
    }
}

impl crate::Engine {
    /// 7.38.1 S2.1 (MATRIX #20) — row locks for UPDATE / DELETE
    /// targets, the write-side twin of the FOR UPDATE walk above.
    /// PG's READ COMMITTED serialises same-row writers through tuple
    /// locks: the first updater holds, later ones wait. The engine
    /// never parks (that would wedge every connection, including the
    /// holder's COMMIT) — `WouldBlock` maps to
    /// [`crate::EngineError::LockWouldBlock`] and the SERVER retries
    /// outside the engine guard, exactly the round-299 shape.
    ///
    /// Outcome mapping mirrors the SELECT walk: a named deadlock
    /// victim dies with 40P01, a non-victim keeps waiting.
    pub(crate) fn lock_dml_rows(
        &mut self,
        rel: RelId,
        rids: &[spg_storage::row_header::RowId],
        mode: LockMode,
        version: u64,
    ) -> Result<(), crate::EngineError> {
        let kin = self.lock_kin();
        for rid in rids {
            // Bound first: the arms below note the wait, which takes the
            // lock table again.
            let outcome = {
                let mut locks = self.shared.locks.lock();
                let outcome = locks.acquire_among(rel, *rid, mode, version, WaitPolicy::Wait, &kin);
                self.capture_transaction_deadlock(&locks, &outcome, version);
                outcome
            };
            match outcome {
                LockOutcome::Granted => {}
                LockOutcome::WouldBlock { on } => {
                    self.note_wait(&on, Some((rel, *rid, mode)), version);
                    return Err(crate::EngineError::LockWouldBlock);
                }
                LockOutcome::Deadlock { victim } if victim == version => {
                    let verb = crate::lock_context::verb(mode, false);
                    return Err(self.deadlock_on_row(rel, *rid, verb));
                }
                LockOutcome::Deadlock { .. } => {
                    // whom it waits for, so the victim's DETAIL can go round the cycle
                    let on = self.shared.locks.lock().blockers_of(version);
                    self.note_wait(&on, Some((rel, *rid, mode)), version);
                    return Err(crate::EngineError::LockWouldBlock);
                }
                // Wait policy never yields Skip / NotAvailable.
                LockOutcome::Skip | LockOutcome::NotAvailable => {
                    return Err(crate::EngineError::LockWouldBlock);
                }
            }
        }
        Ok(())
    }
}

/// How PG spells the clause in diagnostics.
pub(crate) const fn lock_verb(s: spg_sql::ast::LockStrength) -> &'static str {
    use spg_sql::ast::LockStrength as LS;
    match s {
        LS::Update => "FOR UPDATE",
        LS::NoKeyUpdate => "FOR NO KEY UPDATE",
        LS::Share => "FOR SHARE",
        LS::KeyShare => "FOR KEY SHARE",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: RelId = RelId(1);
    fn row(n: u64) -> RowId {
        RowId(n)
    }

    #[test]
    fn conflict_matrix_matches_pg() {
        use LockMode::{Exclusive, KeyShare, NoKeyUpdate, Share};
        // Row = held, Col = requested. true = conflict (blocks).
        assert!(!KeyShare.conflicts_with(KeyShare));
        assert!(!KeyShare.conflicts_with(Share));
        assert!(!KeyShare.conflicts_with(NoKeyUpdate));
        assert!(KeyShare.conflicts_with(Exclusive));

        assert!(!Share.conflicts_with(KeyShare));
        assert!(!Share.conflicts_with(Share));
        assert!(Share.conflicts_with(NoKeyUpdate));
        assert!(Share.conflicts_with(Exclusive));

        assert!(!NoKeyUpdate.conflicts_with(KeyShare)); // load-bearing
        assert!(NoKeyUpdate.conflicts_with(Share));
        assert!(NoKeyUpdate.conflicts_with(NoKeyUpdate));
        assert!(NoKeyUpdate.conflicts_with(Exclusive));

        assert!(Exclusive.conflicts_with(KeyShare));
        assert!(Exclusive.conflicts_with(Share));
        assert!(Exclusive.conflicts_with(NoKeyUpdate));
        assert!(Exclusive.conflicts_with(Exclusive));
    }

    #[test]
    fn compatible_locks_both_granted() {
        let mut t = LockTable::new();
        // FK check (KeyShare) + non-key UPDATE (NoKeyUpdate) on the same
        // row both succeed — the concurrency win we match.
        assert_eq!(
            t.acquire(R, row(1), LockMode::KeyShare, 10, WaitPolicy::Wait),
            LockOutcome::Granted
        );
        assert_eq!(
            t.acquire(R, row(1), LockMode::NoKeyUpdate, 20, WaitPolicy::Wait),
            LockOutcome::Granted
        );
    }

    #[test]
    fn exclusive_blocks_and_nowait_skiplocked_report() {
        let mut t = LockTable::new();
        assert_eq!(
            t.acquire(R, row(1), LockMode::Exclusive, 10, WaitPolicy::Wait),
            LockOutcome::Granted
        );
        // A conflicting Wait parks.
        match t.acquire(R, row(1), LockMode::Exclusive, 20, WaitPolicy::Wait) {
            LockOutcome::WouldBlock { on } => assert_eq!(on, alloc::vec![10]),
            other => panic!("expected WouldBlock, got {other:?}"),
        }
        // NoWait / SkipLocked report immediately instead.
        assert_eq!(
            t.acquire(R, row(1), LockMode::Exclusive, 30, WaitPolicy::NoWait),
            LockOutcome::NotAvailable
        );
        assert_eq!(
            t.acquire(R, row(1), LockMode::Exclusive, 40, WaitPolicy::SkipLocked),
            LockOutcome::Skip
        );
    }

    #[test]
    fn release_lets_a_waiter_in() {
        let mut t = LockTable::new();
        t.acquire(R, row(1), LockMode::Exclusive, 10, WaitPolicy::Wait);
        t.acquire(R, row(1), LockMode::Exclusive, 20, WaitPolicy::Wait);
        t.release_all(10);
        assert_eq!(
            t.acquire(R, row(1), LockMode::Exclusive, 20, WaitPolicy::Wait),
            LockOutcome::Granted
        );
        assert_eq!(t.locked_row_count(), 1);
        t.release_all(20);
        assert_eq!(t.locked_row_count(), 0);
    }

    #[test]
    fn deadlock_cycle_aborts_the_first_waiter() {
        let mut t = LockTable::new();
        // tx10 holds row1, tx20 holds row2.
        t.acquire(R, row(1), LockMode::Exclusive, 10, WaitPolicy::Wait);
        t.acquire(R, row(2), LockMode::Exclusive, 20, WaitPolicy::Wait);
        // tx10 waits for row2 (held by 20): edge 10 -> 20.
        assert!(matches!(
            t.acquire(R, row(2), LockMode::Exclusive, 10, WaitPolicy::Wait),
            LockOutcome::WouldBlock { .. }
        ));
        // tx20 waits for row1 (held by 10): edge 20 -> 10 closes the
        // cycle → abort the one that waited first (10).
        assert_eq!(
            t.acquire(R, row(1), LockMode::Exclusive, 20, WaitPolicy::Wait),
            LockOutcome::Deadlock { victim: 10 }
        );
    }

    #[test]
    fn relock_same_version_is_idempotent() {
        let mut t = LockTable::new();
        assert_eq!(
            t.acquire(R, row(1), LockMode::Exclusive, 10, WaitPolicy::Wait),
            LockOutcome::Granted
        );
        // Same version re-locking the same row never blocks on itself.
        assert_eq!(
            t.acquire(R, row(1), LockMode::Exclusive, 10, WaitPolicy::Wait),
            LockOutcome::Granted
        );
    }

    fn rel(n: u64) -> RelId {
        RelId(n)
    }

    /// 9.2.0 — PostgreSQL's table-level conflict table, row by row as its
    /// documentation prints it (requested mode down, held mode across).
    #[test]
    fn table_lock_conflicts_match_pg() {
        use TableLockMode::*;
        let modes = [
            AccessShare,
            RowShare,
            RowExclusive,
            ShareUpdateExclusive,
            Share,
            ShareRowExclusive,
            Exclusive,
            AccessExclusive,
        ];
        let x = true;
        let o = false;
        let table = [
            [o, o, o, o, o, o, o, x],
            [o, o, o, o, o, o, x, x],
            [o, o, o, o, x, x, x, x],
            [o, o, o, x, x, x, x, x],
            [o, o, x, x, o, x, x, x],
            [o, o, x, x, x, x, x, x],
            [o, x, x, x, x, x, x, x],
            [x, x, x, x, x, x, x, x],
        ];
        for (r, req) in modes.iter().enumerate() {
            for (h, held) in modes.iter().enumerate() {
                assert_eq!(
                    rel_modes_conflict(*held, *req),
                    table[r][h],
                    "{req:?} requested beside {held:?} held"
                );
            }
        }
        let strong: Vec<_> = modes.iter().filter(|m| rel_mode_is_strong(**m)).collect();
        assert_eq!(
            strong,
            [&Share, &ShareRowExclusive, &Exclusive, &AccessExclusive]
        );
    }

    /// A statement waiting for a row takes its table lock after it began to
    /// wait; that grant must not erase its wait. It did, so a DDL queueing
    /// behind it found no cycle, and when the statement waited again it was
    /// the later waiter: the DDL, not the statement, was aborted.
    #[test]
    fn a_table_lock_granted_to_a_row_waiter_keeps_its_wait() {
        use TableLockMode::*;
        let mut t = LockTable::new();
        let w = WaitPolicy::Wait;
        assert_eq!(
            t.acquire(R, row(0), LockMode::Exclusive, 10, w),
            LockOutcome::Granted
        );
        assert_eq!(
            t.acquire_relation(R, RowExclusive, 1, 10, w),
            LockOutcome::Granted
        );
        assert!(matches!(
            t.acquire(R, row(0), LockMode::Exclusive, 20, w),
            LockOutcome::WouldBlock { .. }
        ));
        assert_eq!(
            t.acquire_relation(R, RowExclusive, 2, 20, w),
            LockOutcome::Granted
        );
        assert_eq!(
            t.acquire_relation(R, AccessExclusive, 1, 10, w),
            LockOutcome::Deadlock { victim: 20 }
        );
    }

    /// 9.2.0 — a waiting `AccessExclusive` blocks a reader that arrives
    /// after it, but not a session that already holds a lock on the table.
    #[test]
    fn a_waiting_request_holds_back_later_ones_but_not_holders() {
        use TableLockMode::*;
        let mut t = LockTable::new();
        let w = WaitPolicy::Wait;
        assert_eq!(
            t.acquire_relation(rel(1), AccessShare, 1, 10, w),
            LockOutcome::Granted
        );
        assert!(matches!(
            t.acquire_relation(rel(1), AccessExclusive, 2, 20, w),
            LockOutcome::WouldBlock { .. }
        ));
        assert_eq!(
            t.acquire_relation(rel(1), AccessShare, 3, 30, w),
            LockOutcome::WouldBlock {
                on: alloc::vec![20]
            },
            "a later reader queues behind the waiting request"
        );
        assert_eq!(
            t.acquire_relation(rel(1), RowExclusive, 1, 10, w),
            LockOutcome::Granted,
            "a holder does not queue behind a request waiting for it"
        );
        assert_eq!(
            t.acquire_relation(rel(1), Share, 3, 30, WaitPolicy::NoWait),
            LockOutcome::NotAvailable
        );
        assert_eq!(t.strong_relation_locks(), 1);
        // Session 1's transaction ends: the waiting request is next.
        t.release_all(10);
        assert_eq!(
            t.acquire_relation(rel(1), AccessExclusive, 2, 21, w),
            LockOutcome::Granted
        );
        assert!(matches!(
            t.acquire_relation(rel(1), AccessShare, 3, 30, w),
            LockOutcome::WouldBlock { .. }
        ));
        t.release_relations_of(2);
        assert_eq!(
            t.acquire_relation(rel(1), AccessShare, 3, 30, w),
            LockOutcome::Granted
        );
        assert_eq!(t.strong_relation_locks(), 0);
    }

    /// 9.2.0 — a request whose wait was given up leaves the queue, and a
    /// request that retries keeps its place with its new version.
    #[test]
    fn a_withdrawn_request_leaves_and_a_retry_keeps_its_place() {
        use TableLockMode::*;
        let mut t = LockTable::new();
        let w = WaitPolicy::Wait;
        assert_eq!(
            t.acquire_relation(rel(1), RowExclusive, 1, 10, w),
            LockOutcome::Granted
        );
        assert!(matches!(
            t.acquire_relation(rel(1), Share, 2, 20, w),
            LockOutcome::WouldBlock { .. }
        ));
        // The same session asks again under the next statement version.
        assert!(matches!(
            t.acquire_relation(rel(1), Share, 2, 22, w),
            LockOutcome::WouldBlock { .. }
        ));
        assert_eq!(
            t.acquire_relation(rel(1), RowExclusive, 3, 30, w),
            LockOutcome::WouldBlock {
                on: alloc::vec![22]
            }
        );
        t.withdraw_relation_requests(2);
        assert_eq!(
            t.acquire_relation(rel(1), RowExclusive, 3, 30, w),
            LockOutcome::Granted
        );
    }

    /// 9.2.0 — a table lock and a row lock can close one deadlock.
    #[test]
    fn a_cycle_through_a_table_lock_and_a_row_lock_is_a_deadlock() {
        use TableLockMode::*;
        let mut t = LockTable::new();
        let w = WaitPolicy::Wait;
        assert_eq!(
            t.acquire_relation(rel(1), AccessShare, 1, 10, w),
            LockOutcome::Granted
        );
        assert_eq!(
            t.acquire(rel(2), row(1), LockMode::Exclusive, 20, w),
            LockOutcome::Granted
        );
        assert!(matches!(
            t.acquire(rel(2), row(1), LockMode::Exclusive, 10, w),
            LockOutcome::WouldBlock { .. }
        ));
        assert_eq!(
            t.acquire_relation(rel(1), AccessExclusive, 2, 20, w),
            LockOutcome::Deadlock { victim: 10 }
        );
    }
}
