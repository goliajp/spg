//! 9.2.0 — the committed database, as every connection sees it.
//!
//! The base catalog and what is decided together with it — the writer
//! versions in flight, the commit sequence, roles, publications,
//! subscriptions, planner statistics, materialized-view bookkeeping — are
//! one [`World`]. A connection's engine handle reaches it through
//! [`WorldRef`]:
//!
//! - `Owned`: the handle holds it alone and may change it (an embedded
//!   engine always; a server connection for a statement that writes);
//! - `Shared`: the handle reads it next to other readers, and asking to
//!   change it is a bug, reported as one — a write that went to a private
//!   copy instead would be lost without a word;
//! - `Detached`: between statements; nothing may be read.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use spg_storage::Catalog;

use crate::users::UserStore;
use crate::{RowChange, publications, statistics, subscriptions};

#[derive(Debug, Default, Clone)]
pub(crate) struct World {
    /// Committed catalog — what survives `Engine::snapshot()` and what
    /// outside-TX `SELECT`s read.
    pub(crate) catalog: Catalog,
    /// v7.37.15 (Phase C) — versions allocated by in-flight
    /// writers. Snapshot construction folds this into the
    /// `Snapshot.in_progress` set so concurrent readers (or readers
    /// inside an older snapshot's REPEATABLE READ) don't see
    /// uncommitted writes.
    ///
    /// SPG's single-writer invariant means at most one writer
    /// version sits here at any moment (the one currently
    /// executing inside the engine write lock). The set survives
    /// engine clones because tx-commit removes versions before the
    /// `Engine::snapshot_data` returns, so a snapshot taken after
    /// commit observes an empty set.
    ///
    /// `BTreeSet` (not Vec) so iteration is sorted — Snapshot
    /// constructor expects the input sorted for binary-search
    /// `contains` correctness.
    pub(crate) active_writer_versions: BTreeSet<u64>,
    /// v7.37.15 (Phase C.2) — writer versions that ABORTED (rolled
    /// back). The engine-side visibility oracle ([`Self::xact_status`])
    /// consults this to report `Aborted` for a version that left the
    /// in-flight set via rollback rather than commit — the third state
    /// the abort-aware [`spg_storage::snapshot::Snapshot::visible_with_status`]
    /// needs once Phase C.3's in-place writes leave aborted stamps in
    /// place. Pruned below `oldest_active` by vacuum (Phase D); until
    /// then it grows only with rolled-back transactions (a never-die
    /// follow-up, not a commit-path leak).
    pub(crate) aborted_versions: BTreeSet<u64>,
    /// Monotonic, bumped once per successful COMMIT.
    pub(crate) commit_seq: u64,
    /// v7.39 (round 552) — the COMMIT SEQUENCE at which each table was
    /// last written. Commit order, not begin order: a transaction that
    /// began first can commit last, so the writer version allocated at
    /// BEGIN cannot answer "did this change after I read it".
    pub(crate) table_last_commit: BTreeMap<String, u64>,
    /// v7.39 (round 196) — bumped after every completed statement that
    /// ran OUTSIDE a transaction block (any autocommit statement, plus
    /// COMMIT itself via the post-statement check). An open tx whose
    /// `rebased_at_epoch` equals this value knows the committed base
    /// hasn't moved and skips the per-statement RC rebase (whose
    /// write-set extraction full-scans every touched table).
    /// Over-approximation is deliberate: read-only statements bump it
    /// too, which only costs an extra (correct) rebase.
    pub(crate) commit_epoch: u64,
    /// v4.1 RBAC user table. Empty means "no RBAC configured yet" —
    /// the server decides what that means at the auth boundary
    /// (open mode vs legacy single-password mode). User CRUD goes
    /// through `create_user`/`drop_user`/`verify_user`; persistence
    /// rides the snapshot envelope alongside the catalog.
    pub(crate) users: UserStore,
    /// v6.1.2 logical-replication publication catalog. Empty until
    /// `CREATE PUBLICATION` runs. Persistence rides the v3 envelope
    /// trailer (see `build_envelope`).
    pub(crate) publications: publications::Publications,
    /// v6.1.4 logical-replication subscription catalog. Empty until
    /// `CREATE SUBSCRIPTION` runs. Persistence rides the v4 envelope
    /// trailer.
    pub(crate) subscriptions: subscriptions::Subscriptions,
    /// v6.2.0 — per-column statistics for the cost-based optimizer.
    /// Populated by `ANALYZE`; queried via `spg_statistic` virtual
    /// table. Persistence rides the v5 envelope trailer.
    pub(crate) statistics: statistics::Statistics,
    /// v7.16.2 — true on the temp Engine an outer
    /// `exec_select_with_meta_views` builds, telling that
    /// temp engine "stop short-circuiting into the meta-view
    /// path — your catalog already has the materialised
    /// tables; just run the regular SELECT." Without this we'd
    /// infinite-loop since the meta-view name (e.g.
    /// `__spg_info_columns`) still triggers
    /// `select_references_meta_view`.
    pub(crate) meta_views_materialised: bool,
    /// v7.39 (round 735, S14/B3) — per-materialized-view refresh
    /// watermark: the (table, change-seq) pairs its last full refresh
    /// saw. When every dependency's seq is unchanged, REFRESH is an
    /// O(1) no-op — an incremental-maintenance first step PG does not
    /// have (its REFRESH always recomputes).
    pub(crate) matview_refresh_watermark: alloc::collections::BTreeMap<String, Vec<(String, u64)>>,
    /// v7.39 (round 736, S14/B3 knife 2) — delta-maintainable
    /// materialized views: mv name -> its single base table. Registered
    /// at CREATE MATERIALIZED VIEW / full REFRESH when the body is a
    /// single-stored-table pure projection (no aggregates / joins /
    /// CTEs / subqueries / DISTINCT / ORDER / LIMIT / windows / SRFs).
    pub(crate) matview_maintainable: alloc::collections::BTreeMap<String, String>,
    /// Buffered base-table row changes per maintainable view, fanned
    /// out from the statement redo drain. Capped (see
    /// `MATVIEW_DELTA_CEILING`); an overflowed view falls back to a
    /// full refresh — never-die, never-stale.
    pub(crate) matview_delta_buf: alloc::collections::BTreeMap<String, Vec<RowChange>>,
    pub(crate) matview_delta_overflow: alloc::collections::BTreeSet<String>,
    /// v7.39 (round 738, S14/B3 knife 3) — per-view row map: expected
    /// PHYSICAL length of the view's backing table, plus base-row
    /// RowId -> view row position. Built only by the maintainable full
    /// refresh's internal scan (the SQL path cannot see rowids), and
    /// consulted by the delete/tombstone delta arms. In-memory: restart
    /// or any length mismatch (a vacuum moved rows) -> full refresh.
    pub(crate) matview_row_map: BTreeMap<String, (usize, BTreeMap<u64, usize>)>,
}

/// How a handle holds the [`World`]; see the module docs.
// One per engine handle, never in a collection: its size costs nothing,
// and boxing `Owned` would add a pointer chase to every catalog access.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub(crate) enum WorldRef {
    Owned(World),
    /// A write section's: the one reference, changed in place.
    Exclusive(Arc<World>),
    Shared(Arc<World>),
    Detached,
}

impl Default for WorldRef {
    fn default() -> Self {
        WorldRef::Owned(World::default())
    }
}

impl core::ops::Deref for WorldRef {
    type Target = World;
    fn deref(&self) -> &World {
        match self {
            WorldRef::Owned(w) => w,
            WorldRef::Exclusive(w) | WorldRef::Shared(w) => w,
            WorldRef::Detached => {
                panic!("the committed database was read outside a statement")
            }
        }
    }
}

impl core::ops::DerefMut for WorldRef {
    fn deref_mut(&mut self) -> &mut World {
        match self {
            WorldRef::Owned(w) => w,
            // `WorldLock::write` hands out a reference no one else holds,
            // and a write section keeps it to itself.
            WorldRef::Exclusive(w) => {
                Arc::get_mut(w).expect("a write section's world has no other holder")
            }
            WorldRef::Shared(_) => {
                panic!("the committed database was written by a statement that only reads it")
            }
            WorldRef::Detached => {
                panic!("the committed database was written outside a statement")
            }
        }
    }
}

/// 9.2.0 — where the committed database lives while connections take
/// turns: a writer holds it alone, readers share it. The guard is
/// `crate::Section`; this is only the bookkeeping, with no unsafe code
/// (a `Mutex` over the counts and a `Condvar` to wait on).
///
/// A waiting writer keeps new readers out, so a stream of statements
/// cannot starve a COMMIT.
#[cfg(feature = "std")]
#[derive(Debug, Default)]
pub(crate) struct WorldLock {
    state: std::sync::Mutex<LockState>,
    changed: std::sync::Condvar,
}

#[cfg(feature = "std")]
#[derive(Debug, Default)]
struct LockState {
    world: Option<Arc<World>>,
    readers: usize,
    writer: bool,
    writers_waiting: usize,
    /// Threads inside `wait`. A section leaving with no one waiting
    /// wakes no one: `notify_all` is a futex syscall even with no
    /// waiters, and a read section's end paid it every time (2.3% of a
    /// one-client transaction).
    sleepers: usize,
}

#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "std")]
impl WorldLock {
    fn state(&self) -> std::sync::MutexGuard<'_, LockState> {
        // Nothing runs under this mutex but the counts' own updates.
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn wait<'a>(
        &self,
        mut st: std::sync::MutexGuard<'a, LockState>,
    ) -> std::sync::MutexGuard<'a, LockState> {
        st.sleepers += 1;
        let mut st = self
            .changed
            .wait(st)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.sleepers -= 1;
        st
    }

    /// Wake the waiters, if there are any; `st` is released first.
    fn wake(&self, st: std::sync::MutexGuard<'_, LockState>) {
        let anyone = st.sleepers > 0;
        drop(st);
        if anyone {
            self.changed.notify_all();
        }
    }

    /// Whether a world has been put here (`Engine::detach_world`).
    pub(crate) fn is_installed(&self) -> bool {
        let st = self.state();
        st.world.is_some() || st.writer
    }

    pub(crate) fn install(&self, world: World) {
        let mut st = self.state();
        st.world = Some(Arc::new(world));
        self.wake(st);
    }

    /// Wait until no one else holds the world, then take it.
    pub(crate) fn write(&self) -> Arc<World> {
        let mut st = self.state();
        st.writers_waiting += 1;
        while st.writer || st.readers > 0 {
            st = self.wait(st);
        }
        st.writers_waiting -= 1;
        // Taken before `writer` is set: a panic here leaves the counts as
        // they were for everyone else.
        let arc = st
            .world
            .take()
            .expect("a detached engine's world is installed before any section");
        st.writer = true;
        drop(st);
        // Unique: a reader drops its handle on the world before it leaves
        // (`end_read`). Were one kept anyway, copying keeps every reader's
        // view intact and costs only time; panicking here would leave
        // `writer` set and every connection waiting forever.
        let mut arc = arc;
        if Arc::get_mut(&mut arc).is_none() {
            arc = Arc::new((*arc).clone());
        }
        arc
    }

    /// Give back what `write` took. The same allocation goes back: a write
    /// section re-boxing the world was 3.75% of a transaction's profile.
    pub(crate) fn end_write(&self, world: Arc<World>) {
        let mut st = self.state();
        st.world = Some(world);
        st.writer = false;
        self.wake(st);
    }

    /// Wait until no writer holds or awaits the world, then share it.
    pub(crate) fn read(&self) -> Arc<World> {
        let mut st = self.state();
        while st.writer || st.writers_waiting > 0 {
            st = self.wait(st);
        }
        let world = st
            .world
            .clone()
            .expect("a detached engine's world is installed before any section");
        st.readers += 1;
        world
    }

    /// The caller has already dropped the `Arc` `read` gave it.
    pub(crate) fn end_read(&self) {
        let mut st = self.state();
        st.readers -= 1;
        if st.readers == 0 {
            self.wake(st);
        }
    }
}
