//! v7.37.15 (Phase C.4) — row-level lock table, the four PG tuple-lock
//! modes, and wait-for deadlock detection.
//!
//! ## Why this exists
//!
//! Phase C's in-place write path (C.3) lets concurrent transactions
//! update / delete different rows without blocking. But two writers
//! that touch the SAME row must serialise, and a `SELECT ... FOR
//! UPDATE` must be able to reserve rows ahead of the write. This
//! module is the lock table that arbitrates: it keys locks on the
//! stable `(RelId, RowId)` identity (Phase C.1) so a held lock keeps
//! naming the same row across concurrent compaction.
//!
//! ## Additive at this commit
//!
//! Pure `no_std` logic with no consumer yet: the write path (C.3/C.4)
//! calls `acquire` / `release_all`, and the host (`spg-server`,
//! thread-per-connection) parks a waiting thread behind a `Parker`
//! informed by [`LockOutcome::WouldBlock`]. The engine core only
//! records the wait-for edges and runs the cycle detector — keeping it
//! `no_std` (no thread primitives leak into the core). Under today's
//! single external engine lock the table is mutated serially; the
//! sharded lock-free version is Phase C.5.
//!
//! ## The four modes and their conflicts
//!
//! Mirrors PG's tuple-lock strengths (weakest → strongest):
//! `KeyShare < Share < NoKeyUpdate < Exclusive`. The load-bearing
//! compatibility is `KeyShare ∥ NoKeyUpdate`: an FK existence check
//! (`FOR KEY SHARE`) runs concurrently with a non-key `UPDATE`
//! (`NoKeyUpdate`) on the same parent row — a real concurrency win we
//! match, not a coincidence.

extern crate alloc;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use spg_sql::ast::TableLockMode;
use spg_storage::row_header::{RelId, RowId};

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

/// A PG tuple-lock strength. `FOR KEY SHARE` / `FOR SHARE` / `FOR NO
/// KEY UPDATE` / `FOR UPDATE`, plus the implicit modes a write takes:
/// a key-touching UPDATE or any DELETE takes `Exclusive`; a non-key
/// UPDATE takes `NoKeyUpdate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum LockMode {
    KeyShare,
    Share,
    NoKeyUpdate,
    Exclusive,
}

impl LockMode {
    /// PG tuple-lock conflict matrix. `held.conflicts_with(requested)`
    /// is true iff a currently-held lock in mode `self` blocks a new
    /// request in mode `requested`.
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
    /// Block until the lock is granted (the default DML behaviour and
    /// bare `FOR UPDATE`).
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
    /// The request conflicts and the policy is `Wait`; the caller
    /// should park until one of `on` releases. The wait-for edges are
    /// already recorded, and no cycle was found.
    WouldBlock { on: Vec<u64> },
    /// `SkipLocked` policy and the row is locked — skip it.
    Skip,
    /// `NoWait` policy and the row is locked — fail the statement.
    NotAvailable,
    /// Granting the wait would close a wait-for cycle; the caller must
    /// abort transaction `victim` (the youngest in the cycle) with a
    /// deadlock error rather than park.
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
/// `Clone` to match the engine's other transient concurrency state
/// (`active_writer_versions`) that rides on `Engine`; the shared
/// (non-cloned) lock manager is Phase C.5, when the single engine lock
/// is split.
#[derive(Debug, Default, Clone)]
pub struct LockTable {
    entries: BTreeMap<(RelId, RowId), LockEntry>,
    /// 9.2.0 — table-level locks.
    relations: BTreeMap<RelId, RelEntry>,
    /// `waiter → versions it is blocked on`. Rebuilt as waits are
    /// added / released; the deadlock detector walks it.
    wait_for: BTreeMap<u64, BTreeSet<u64>>,
}

impl LockTable {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Try to acquire `mode` on `(rel, row)` for transaction
    /// `version`. Re-locking a row this version already holds upgrades
    /// in place (idempotent for equal-or-weaker modes).
    pub fn acquire(
        &mut self,
        rel: RelId,
        row: RowId,
        mode: LockMode,
        version: u64,
        policy: WaitPolicy,
    ) -> LockOutcome {
        let entry = self.entries.entry((rel, row)).or_default();

        // Collect the distinct conflicting holders (never conflict with
        // your own held lock — self-conflict would deadlock trivially).
        let mut blockers: Vec<u64> = Vec::new();
        for &(hv, hmode) in &entry.holders {
            if hv != version && hmode.conflicts_with(mode) && !blockers.contains(&hv) {
                blockers.push(hv);
            }
        }

        if blockers.is_empty() {
            // Grant: record the holder if not already present.
            if !entry
                .holders
                .iter()
                .any(|&(hv, hm)| hv == version && hm == mode)
            {
                entry.holders.push((version, mode));
            }
            // A previously-parked waiter that now gets in drops its
            // wait edges.
            entry.waiters.retain(|&w| w != version);
            self.wait_for.remove(&version);
            return LockOutcome::Granted;
        }

        match policy {
            WaitPolicy::NoWait => LockOutcome::NotAvailable,
            WaitPolicy::SkipLocked => LockOutcome::Skip,
            WaitPolicy::Wait => {
                if !entry.waiters.contains(&version) {
                    entry.waiters.push(version);
                }
                let edges = self.wait_for.entry(version).or_default();
                for &b in &blockers {
                    edges.insert(b);
                }
                // Deadlock check: does following wait-for edges from
                // `version` return to `version`?
                if let Some(cycle) = self.find_cycle(version) {
                    // Abort the youngest (highest version) in the cycle.
                    let victim = cycle.into_iter().max().unwrap_or(version);
                    return LockOutcome::Deadlock { victim };
                }
                LockOutcome::WouldBlock { on: blockers }
            }
        }
    }

    /// Release every lock + wait held by `version` (transaction end:
    /// commit or abort). Removes it from all entries and the wait-for
    /// graph, and drops now-empty entries.
    pub fn release_all(&mut self, version: u64) {
        self.entries.retain(|_, e| {
            e.holders.retain(|&(hv, _)| hv != version);
            e.waiters.retain(|&w| w != version);
            !(e.holders.is_empty() && e.waiters.is_empty())
        });
        // Table locks taken under it; a session's place in a queue is its
        // own to give up (`withdraw_relation_requests`).
        self.relations.retain(|_, e| {
            e.granted.retain(|h| h.version != version);
            !(e.granted.is_empty() && e.queue.is_empty())
        });
        self.wait_for.remove(&version);
        for edges in self.wait_for.values_mut() {
            edges.remove(&version);
        }
    }

    /// 9.2.0 — take `mode` on table `rel` for session `owner`, writing
    /// under `version`.
    ///
    /// Granted unless another session holds a conflicting mode, or — for
    /// a session that holds nothing on the table yet — asked for one
    /// earlier and still waits: a request that waits blocks the ones
    /// behind it, so an `ALTER TABLE` waiting for a long transaction is
    /// not overtaken forever by the writers arriving after it. A session
    /// already holding a lock on the table does not queue behind a waiter,
    /// which would otherwise wait for it.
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
            });
            e.queue.retain(|q| q.owner != owner);
            self.wait_for.remove(&version);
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
                    }),
                }
                self.wait_on_versions(version, &blockers)
            }
        }
    }

    /// 9.2.0 — every table lock of session `owner`, held or asked for:
    /// its transaction, or the statement it ran outside one, has ended.
    pub fn release_relations_of(&mut self, owner: u32) {
        self.relations.retain(|_, e| {
            e.granted.retain(|h| h.owner != owner);
            e.queue.retain(|q| q.owner != owner);
            !(e.granted.is_empty() && e.queue.is_empty())
        });
    }

    /// 9.2.0 — session `owner` stops waiting for table locks (its wait
    /// timed out or was cancelled); what it holds, it keeps.
    pub fn withdraw_relation_requests(&mut self, owner: u32) {
        self.relations.retain(|_, e| {
            e.queue.retain(|q| q.owner != owner);
            !(e.granted.is_empty() && e.queue.is_empty())
        });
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
    /// those holding a conflicting mode, and those asking for one ahead of
    /// it in the queue — what `pg_blocking_pids` counts, and the same
    /// question [`Self::acquire_relation`] asks.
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

    /// 8.0.3 — park `waiter` behind whole transactions rather than a
    /// row: the ones holding an uncommitted key it wants to write.
    ///
    /// PG makes a writer that meets another transaction's in-progress
    /// unique key wait for that transaction to end, and the wait is a
    /// wait-for edge like any other — two transactions each inserting
    /// the key the other already holds is a deadlock, and PG names a
    /// victim. The same graph, so the same detector sees both kinds of
    /// cycle, including one that mixes a row lock with a key.
    pub fn wait_on_versions(&mut self, waiter: u64, blockers: &[u64]) -> LockOutcome {
        let edges = self.wait_for.entry(waiter).or_default();
        for &b in blockers {
            if b != waiter {
                edges.insert(b);
            }
        }
        if let Some(cycle) = self.find_cycle(waiter) {
            let victim = cycle.into_iter().max().unwrap_or(waiter);
            return LockOutcome::Deadlock { victim };
        }
        LockOutcome::WouldBlock {
            on: blockers.to_vec(),
        }
    }

    /// 8.0.3 — `waiter` is no longer blocked: drop its wait-for edges.
    /// A stale edge would let a later, unrelated wait close a cycle that
    /// no longer exists and abort a transaction that was never at fault.
    pub fn clear_wait(&mut self, waiter: u64) {
        self.wait_for.remove(&waiter);
    }

    /// Number of rows with at least one holder or waiter. For
    /// `pg_locks` enumeration (Phase C.4) and tests.
    #[must_use]
    pub fn locked_row_count(&self) -> usize {
        self.entries.len()
    }

    /// 9.0.4 — every lock this table holds or is being waited on, as
    /// `(relation, row, writer version, mode, granted)`.
    ///
    /// `pg_locks` answered an empty row set from v7.37.14 — "until
    /// v7.37.15", said the comment, and v7.37.15 built this table
    /// without coming back for it. An operator watching for contention
    /// saw nothing, ever, on a server whose rows were locked.
    #[must_use]
    pub fn enumerate(&self) -> Vec<(RelId, RowId, u64, LockMode, bool)> {
        let mut out = Vec::new();
        for (&(rel, row), entry) in &self.entries {
            for &(version, mode) in &entry.holders {
                out.push((rel, row, version, mode, true));
            }
            for &version in &entry.waiters {
                // A waiter's mode is not kept per row — the wait-for
                // graph is keyed on the version — so report the
                // strongest, which is what a waiter on a held row is
                // blocked by.
                out.push((rel, row, version, LockMode::Exclusive, false));
            }
        }
        out
    }

    /// DFS over `wait_for` from `start`; returns the set of versions on
    /// a cycle through `start`, or `None` if the wait graph is acyclic
    /// from here. Bounded by the number of active waiters.
    fn find_cycle(&self, start: u64) -> Option<BTreeSet<u64>> {
        let mut stack: Vec<u64> = Vec::new();
        let mut on_path: BTreeSet<u64> = BTreeSet::new();
        let mut visited: BTreeSet<u64> = BTreeSet::new();
        stack.push(start);
        // Iterative DFS tracking the current path so we can detect a
        // return to `start`.
        self.dfs_cycle(start, start, &mut on_path, &mut visited, &mut stack)
    }

    fn dfs_cycle(
        &self,
        start: u64,
        node: u64,
        on_path: &mut BTreeSet<u64>,
        visited: &mut BTreeSet<u64>,
        path: &mut Vec<u64>,
    ) -> Option<BTreeSet<u64>> {
        on_path.insert(node);
        visited.insert(node);
        if let Some(edges) = self.wait_for.get(&node) {
            for &next in edges {
                if next == start {
                    // Closed a cycle back to the origin.
                    let mut cyc: BTreeSet<u64> = on_path.iter().copied().collect();
                    cyc.insert(start);
                    return Some(cyc);
                }
                if !on_path.contains(&next) {
                    path.push(next);
                    if let Some(c) = self.dfs_cycle(start, next, on_path, visited, path) {
                        return Some(c);
                    }
                    path.pop();
                }
            }
        }
        on_path.remove(&node);
        None
    }
}

/// v7.39 (round 295, E3 Phase 1b) — the locking pre-pass.
///
/// Runs under `&mut self` from the write dispatch, BEFORE the ordinary
/// SELECT. It reproduces the query's row choice — scan, WHERE, ORDER BY
/// — then walks the ordered rows taking locks until OFFSET+LIMIT is
/// satisfied, and stops.
///
/// Respecting LIMIT here is the whole point. PG locks only the rows it
/// RETURNS; a pre-pass that locked every matching row would be
/// observably wrong — another session's `SKIP LOCKED` would skip rows
/// this query locked but never returned. (RFC §5.6 shortcut B.)
///
/// What it leaves behind is the set of rows it SKIPPED because someone
/// else holds them. The ordinary SELECT that follows excludes those and
/// therefore lands on exactly the rows this pass locked.
impl crate::Engine {
    pub(crate) fn run_locking_prepass(
        &mut self,
        stmt: &spg_sql::ast::SelectStatement,
    ) -> Result<(), crate::EngineError> {
        use spg_sql::ast::{LockStrength as LS, LockWait as LW};
        let Some(lock) = &stmt.locking else {
            return Ok(());
        };
        // Only a plain single-table SELECT carries a row identity all
        // the way here. PG allows joins and CTEs too; refusing them is
        // a recorded gap, not a silent one.
        let Some(from) = &stmt.from else {
            return Ok(()); // `SELECT 1 FOR UPDATE` — no rows to lock.
        };
        let derived = from.primary.lateral_subquery.is_some()
            || from.primary.unnest_expr.is_some()
            || from.primary.generate_series_args.is_some()
            || from.primary.table_fn_call.is_some();
        if !from.joins.is_empty() || derived {
            // PG locks the base rows of a join or a derived table; SPG
            // cannot yet name which relation each result row came from,
            // so no lock is taken here.
            //
            // Refusing the query outright would be a capability
            // regression on SQL PG accepts. Taking no lock SILENTLY is
            // what this whole epic exists to kill. So the gap is
            // announced: the client is told, in the channel PG uses for
            // exactly this kind of "I did something you should know
            // about", and the statement proceeds.
            self.notice(alloc::format!(
                "{} over a join or subquery is accepted but NOT enforced by SPG yet; \
                 rows are returned unlocked",
                lock_verb(lock.strength)
            ));
            return Ok(());
        }
        let tname = from.primary.name.clone();
        // Taken before the catalog borrow below: it may allocate this
        // statement's writer version.
        let stmt_version = self
            .current_tx
            .and_then(|tx| self.tx_writer_versions.get(&tx).copied())
            .unwrap_or_else(|| self.writer_version_for_current_stmt());
        let Some(table) = self.active_catalog().get(&tname) else {
            return Ok(()); // a missing relation is the SELECT's error to raise
        };
        let mode = match lock.strength {
            LS::KeyShare => LockMode::KeyShare,
            LS::Share => LockMode::Share,
            LS::NoKeyUpdate => LockMode::NoKeyUpdate,
            LS::Update => LockMode::Exclusive,
        };
        let policy = match lock.policy {
            LW::Wait => WaitPolicy::Wait,
            LW::NoWait => WaitPolicy::NoWait,
            LW::SkipLocked => WaitPolicy::SkipLocked,
        };
        // 9.0.3 — an autocommit `SELECT … FOR UPDATE` locks under ITS
        // statement's writer version, not under 0.
        //
        // Version 0 is nobody: `release_autocommit_stmt_locks` frees the
        // statement's own version and left these behind, so the SAME
        // connection's next statement waited for a lock nothing would
        // release (`canceling statement due to statement timeout` where
        // PostgreSQL 18.6 answers `UPDATE 1`). And every autocommit
        // statement shared the one version, so two connections locking
        // the same row did not conflict with each other either.
        // 9.2.0 — outside a transaction, a statement that waited keeps one
        // identity for all its tries (see `lock_waits`).
        let version = self.lock_identity(stmt_version);
        let rel = table.rel_id();
        // Reproduce the row choice: visible rows, WHERE, ORDER BY.
        let snap = self.current_snapshot();
        let schema = table.schema_shared();
        let cols: &[spg_storage::ColumnSchema] = &schema.columns;
        let alias = from.primary.alias.clone();
        // 9.2.0 — the executor's context, session settings included: a
        // bare one refused `current_setting('app.tenant')` (the round-525
        // sweep's shape), which a FROM subquery's lock now reaches.
        let ctx = self
            .ev_ctx(cols, alias.as_deref())
            .with_catalog(self.active_catalog());
        // v7.38.2 (R1) — candidates come from the SAME index-seek
        // machinery the executor uses. The 10:40 tpcc profile put this
        // pre-pass at 64% of the serving thread: every FOR UPDATE
        // walked EVERY visible row through the interpreted evaluator
        // while the execution right after it seeks. A seek result is a
        // candidate superset, so the predicate is still re-checked per
        // candidate — same answers, thousands fewer rows touched.
        let alias_or_name = alias.as_deref().unwrap_or(&tname);
        let seeked: Option<alloc::vec::Vec<usize>> = stmt.where_.as_ref().and_then(|pred| {
            crate::index_access::try_index_seek_positions(
                pred,
                cols,
                table,
                alias_or_name,
                &snap,
                self.sess().speaks_mysql,
            )
        });
        // v7.38.2 (R1, red-first pin) — lock by the row's REAL RowId.
        // This walk used to lock `RowId(position)`, but RowIds are
        // dense 1-based while positions are 0-based (and diverge
        // arbitrarily after churn), so `SELECT … FOR UPDATE` locked
        // the WRONG row: it never conflicted with a DML on the same
        // row (which locks via `table.rowids()`), and spuriously
        // blocked writers of a neighbour.
        let mut picked: alloc::vec::Vec<(
            usize,
            spg_storage::row_header::RowId,
            spg_storage::Row<'static>,
        )> = alloc::vec::Vec::new();
        let mut push_if_match =
            |idx: usize, row: &spg_storage::Row<'static>| -> Result<(), crate::EngineError> {
                if let Some(pred) = &stmt.where_ {
                    let keep = crate::eval::eval_expr(pred, row, &ctx)
                        .map_err(crate::EngineError::Eval)?;
                    if !matches!(keep, spg_storage::Value::Bool(true)) {
                        return Ok(());
                    }
                }
                let Some(rid) = table.rowids().get(idx).copied() else {
                    return Ok(());
                };
                picked.push((idx, rid, row.clone()));
                Ok(())
            };
        if let Some(positions) = seeked {
            for idx in positions {
                if let Some(row) = table.rows().get(idx) {
                    push_if_match(idx, row)?;
                }
            }
        } else {
            for (idx, row) in table.scan_visible(&snap) {
                push_if_match(idx, row)?;
            }
        }
        if !stmt.order_by.is_empty() {
            let descs: alloc::vec::Vec<bool> = stmt.order_by.iter().map(|o| o.desc).collect();
            let mut tagged: alloc::vec::Vec<(
                alloc::vec::Vec<crate::orderby::OrderKey>,
                usize,
                spg_storage::row_header::RowId,
            )> = alloc::vec::Vec::with_capacity(picked.len());
            for (idx, rid, row) in &picked {
                tagged.push((
                    crate::orderby::build_order_keys(&stmt.order_by, row, &ctx)?,
                    *idx,
                    *rid,
                ));
            }
            tagged.sort_by(|a, b| crate::orderby::cmp_multi_key(&a.0, &b.0, &descs));
            picked = tagged
                .into_iter()
                .map(|(_, i, rid)| (i, rid, spg_storage::Row::new(alloc::vec::Vec::new())))
                .collect();
        }
        // Walk in result order, locking until the query's window is full.
        let offset = stmt.offset_literal().unwrap_or(0) as usize;
        let limit = stmt.limit_literal().map(|n| n as usize);
        let want = limit.map(|n| n.saturating_add(offset));
        let mut skipped: alloc::collections::BTreeSet<usize> = alloc::collections::BTreeSet::new();
        // 9.2.0 — a run after a wait takes only the rows its first run
        // matched (`epq`); the others are left out of the SELECT too.
        if let Some(epq) = self.epq_rows() {
            let mut kept: alloc::vec::Vec<usize> = picked.iter().map(|p| p.0).collect();
            epq.retain(table, &mut kept, |i| *i);
            let kept: alloc::collections::BTreeSet<usize> = kept.into_iter().collect();
            picked.retain(|(idx, _, _)| {
                let keep = kept.contains(idx);
                if !keep {
                    skipped.insert(*idx);
                }
                keep
            });
        }
        let matched: alloc::vec::Vec<usize> = picked.iter().map(|p| p.0).collect();
        let mut taken = 0usize;
        for (idx, rid, _) in &picked {
            if want.is_some_and(|w| taken >= w) {
                break;
            }
            let outcome = self.acquire_row_lock(rel, *rid, mode, version, policy);
            match outcome {
                LockOutcome::Granted => taken += 1,
                LockOutcome::Skip => {
                    skipped.insert(*idx);
                }
                LockOutcome::NotAvailable => {
                    return Err(crate::EngineError::Unsupported(alloc::format!(
                        "could not obtain lock on row in relation \"{tname}\""
                    )));
                }
                // The caller (the server) drops the engine lock and
                // retries; blocking here would stop every connection,
                // including the one whose COMMIT frees this row.
                LockOutcome::WouldBlock { .. } => {
                    let e = crate::EngineError::LockWouldBlock;
                    self.note_epq_rows(&tname, from.primary.qualified, matched, &e);
                    return Err(e);
                }
                // v7.39 (round 300) — the detector NAMES a victim, and
                // only the victim dies. PG breaks a cycle by aborting
                // one transaction so the other can proceed; erroring on
                // both sides kills work that was never at fault. A
                // non-victim keeps waiting — the victim's rollback
                // releases the row it needs.
                LockOutcome::Deadlock { victim } if victim == version => {
                    return Err(crate::EngineError::LockDeadlock);
                }
                LockOutcome::Deadlock { .. } => {
                    let e = crate::EngineError::LockWouldBlock;
                    self.note_epq_rows(&tname, from.primary.qualified, matched, &e);
                    return Err(e);
                }
            }
        }
        self.lock_skip_rows = Some((tname, skipped));
        Ok(())
    }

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
        for rid in rids {
            // Bound first: the arms below note the wait, which takes the
            // lock table again.
            let outcome =
                self.shared
                    .locks
                    .lock()
                    .acquire(rel, *rid, mode, version, WaitPolicy::Wait);
            match outcome {
                LockOutcome::Granted => {}
                LockOutcome::WouldBlock { on } => {
                    self.note_wait(&on, Some((rel, *rid, mode)), version);
                    return Err(crate::EngineError::LockWouldBlock);
                }
                LockOutcome::Deadlock { victim } if victim == version => {
                    return Err(crate::EngineError::LockDeadlock);
                }
                LockOutcome::Deadlock { .. } => {
                    self.note_wait(&[], Some((rel, *rid, mode)), version);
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
impl crate::Engine {
    /// 9.2.0 — the locking clauses inside a statement's subqueries.
    ///
    /// They were parsed and ignored without a word: measured, one
    /// transaction's `SELECT * FROM (SELECT id FROM t WHERE id = 1 FOR
    /// UPDATE) s` left another's `FOR UPDATE NOWAIT` on the row free to
    /// take it (PostgreSQL 18: 55P03), and the queue shape `UPDATE jobs …
    /// WHERE id = (SELECT id … FOR UPDATE SKIP LOCKED)` waited for the
    /// first worker's row where PostgreSQL skips to the next one.
    ///
    /// An uncorrelated subquery in an expression whose own SELECT locks
    /// is run here, under `&mut self`: the pre-pass locks its rows (and
    /// notes those another transaction holds), the subquery is evaluated
    /// with those excluded, and its value replaces it, so the statement
    /// runs on as before. A lone derived table in FROM gets the pre-pass
    /// and keeps its skip set for the statement. Whatever is still left —
    /// a correlated subquery, a derived table beside a join, a CTE, a
    /// subquery nested in another — is told to the client, as the top
    /// level already does for a join.
    pub(crate) fn lock_nested_subqueries(
        &mut self,
        stmt: &mut spg_sql::ast::Statement,
        cancel: crate::CancelToken<'_>,
    ) -> Result<(), crate::EngineError> {
        use spg_sql::ast::Statement as S;
        if crate::section_safety::nested_locking_strength(stmt).is_none() {
            return Ok(());
        }
        let mut on_expr = |e: &mut spg_sql::ast::Expr| -> Result<(), crate::EngineError> {
            self.lock_expr_subqueries(e, cancel)
        };
        match stmt {
            S::Select(sel) => crate::substitute::walk_select_exprs_mut(sel, &mut on_expr)?,
            S::Insert(i) => crate::substitute::walk_insert_exprs_mut(i, &mut on_expr)?,
            S::Update(u) => crate::substitute::walk_update_exprs_mut(u, &mut on_expr)?,
            S::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, &mut on_expr)?,
            _ => {}
        }
        if let S::Select(sel) = stmt
            && sel.locking.is_none()
            && let Some(from) = &sel.from
            && from.joins.is_empty()
            && let Some(inner) = from.primary.lateral_subquery.as_deref()
            && inner.locking.is_some()
            && !crate::subquery::select_is_correlated(inner)
        {
            let inner = inner.clone();
            self.lock_skip_rows = None;
            self.run_locking_prepass(&inner)?;
            // The derived table is the only relation the statement reads;
            // the skip set stays for its scan and is cleared after the
            // statement (`execute_stmt_with_cancel`).
            if let Some(from) = sel.from.as_mut()
                && let Some(inner) = from.primary.lateral_subquery.as_deref_mut()
            {
                inner.locking = None;
            }
        }
        if let Some(strength) = crate::section_safety::nested_locking_strength(stmt) {
            self.notice(alloc::format!(
                "{} inside this subquery is accepted but NOT enforced by SPG yet; \
                 rows are returned unlocked",
                lock_verb(strength)
            ));
        }
        Ok(())
    }

    fn lock_expr_subqueries(
        &mut self,
        e: &mut spg_sql::ast::Expr,
        cancel: crate::CancelToken<'_>,
    ) -> Result<(), crate::EngineError> {
        use spg_sql::ast::Expr;
        e.for_each_node_mut::<crate::EngineError>(
            &mut |node| {
                let inner = match node {
                    Expr::ScalarSubquery(s)
                    | Expr::Exists { subquery: s, .. }
                    | Expr::InSubquery { subquery: s, .. }
                    | Expr::RowInSubquery { subquery: s, .. }
                    | Expr::RowCmpSubquery { subquery: s, .. } => &**s,
                    _ => return Ok(()),
                };
                if inner.locking.is_none() || crate::subquery::select_is_correlated(inner) {
                    return Ok(());
                }
                let inner = inner.clone();
                self.lock_skip_rows = None;
                self.run_locking_prepass(&inner)?;
                let value = self.subquery_replacement(node, cancel);
                self.lock_skip_rows = None;
                if let Some(v) = value? {
                    *node = v;
                }
                Ok(())
            },
            &mut |_| Ok(()),
        )
    }
}

const fn lock_verb(s: spg_sql::ast::LockStrength) -> &'static str {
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
    fn deadlock_cycle_aborts_youngest() {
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
        // cycle → abort the youngest (20).
        assert_eq!(
            t.acquire(R, row(1), LockMode::Exclusive, 20, WaitPolicy::Wait),
            LockOutcome::Deadlock { victim: 20 }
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
            LockOutcome::Deadlock { victim: 20 }
        );
    }
}
