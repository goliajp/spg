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
//! - `Rows`: the handle writes rows of tables it holds the latches of,
//!   on a copy of the database, next to readers and to writers of other
//!   tables; leaving puts those tables into the database everyone reads
//!   (9.2.0, N3);
//! - `Detached`: between statements; nothing may be read.

use alloc::collections::BTreeMap;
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
    /// 9.2.0 — shared, so a write statement's evaluation context
    /// (`Engine::dml_session`) takes it by a reference count instead of
    /// deep-copying every role and membership per statement.
    pub(crate) users: alloc::sync::Arc<UserStore>,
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
    /// A row section's: `world` is this statement's copy of `base`, and it
    /// may change rows of the tables in `latched` (catalog keys), whose
    /// latches it holds.
    Rows {
        world: alloc::boxed::Box<World>,
        base: Arc<World>,
        latched: Vec<String>,
    },
    Detached,
}

impl Default for WorldRef {
    fn default() -> Self {
        WorldRef::Owned(World::default())
    }
}

impl WorldRef {
    /// Shared with other statements: read, never written.
    pub(crate) const fn is_shared(&self) -> bool {
        matches!(self, WorldRef::Shared(_))
    }

    /// 9.2.0 — a write section's: other statements' database, held alone
    /// for this one.
    pub(crate) const fn is_write_section(&self) -> bool {
        matches!(self, WorldRef::Exclusive(_))
    }

    /// 9.2.0 (N4) — may the committed database be changed through this
    /// reference right now (an owned world, or a write section's)? A read
    /// section shares it and a row section works on a copy.
    pub(crate) const fn can_write_committed(&self) -> bool {
        matches!(self, WorldRef::Owned(_) | WorldRef::Exclusive(_))
    }

    /// 9.2.0 (N3) — a row section's: the catalog keys of the tables it
    /// may write.
    pub(crate) fn latched_tables(&self) -> Option<&[String]> {
        match self {
            WorldRef::Rows { latched, .. } => Some(latched),
            _ => None,
        }
    }
}

impl crate::Engine {
    /// Drop a catalog a statement replaced: after the write section it
    /// was replaced in has let the database go, or now outside one. A
    /// section that runs many statements (a replay) keeps at most
    /// `SECTION_GARBAGE_MAX` of them alive.
    pub(crate) fn discard_catalog(&mut self, old: spg_storage::Catalog) {
        const SECTION_GARBAGE_MAX: usize = 16;
        if matches!(self.world, WorldRef::Exclusive(_)) {
            if self.section_garbage.len() >= SECTION_GARBAGE_MAX {
                self.section_garbage.clear();
            }
            self.section_garbage.push(old);
        }
    }
}

impl core::ops::Deref for WorldRef {
    type Target = World;
    fn deref(&self) -> &World {
        match self {
            WorldRef::Owned(w) => w,
            WorldRef::Exclusive(w) | WorldRef::Shared(w) => w,
            WorldRef::Rows { world, .. } => world,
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
            WorldRef::Rows { world, .. } => world,
            WorldRef::Shared(_) => {
                panic!("the committed database was written by a statement that only reads it")
            }
            WorldRef::Detached => {
                panic!("the committed database was written outside a statement")
            }
        }
    }
}

/// 9.2.0 (N3) — how a row section holds the world: alone, when no one else
/// was in (it is then a write section that may write only its tables), or
/// shared, working on a copy.
#[derive(Debug)]
pub(crate) enum RowsGrant {
    Alone(Arc<World>),
    Shared(Arc<World>),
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
    /// Readers, row sections included.
    readers: usize,
    /// 9.2.0 (N3) — the tables row sections are writing, by catalog key.
    latched: alloc::collections::BTreeSet<String>,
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

/// 9.2.0 (L1) — see [`WorldLock::latch`].
#[cfg(feature = "std")]
pub(crate) enum Latched {
    Alone(Arc<World>),
    Shared(Arc<World>),
}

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

    /// 9.2.0 (N3) — wait until no writer holds or awaits the world and no
    /// row section holds any of `tables`, then latch them and share the
    /// world. `tables` are catalog keys, sorted and distinct (they are
    /// taken all at once, so two sections cannot each wait on the other).
    pub(crate) fn rows(&self, tables: &[String]) -> RowsGrant {
        let mut st = self.state();
        while st.writer || st.writers_waiting > 0 || tables.iter().any(|t| st.latched.contains(t)) {
            st = self.wait(st);
        }
        // No one else is in: take the world as a writer would, and change
        // it in place. A copy shares every table with the database it was
        // taken from, so each write path-copies what it could change in
        // place — worth paying only when someone is reading next to it.
        if st.readers == 0 && st.latched.is_empty() {
            let arc = st
                .world
                .take()
                .expect("a detached engine's world is installed before any section");
            st.writer = true;
            drop(st);
            let mut arc = arc;
            if Arc::get_mut(&mut arc).is_none() {
                arc = Arc::new((*arc).clone());
            }
            return RowsGrant::Alone(arc);
        }
        let world = st
            .world
            .clone()
            .expect("a detached engine's world is installed before any section");
        st.readers += 1;
        st.latched.extend(tables.iter().cloned());
        RowsGrant::Shared(world)
    }

    /// 9.2.0 (N3) — leave a row section: the tables it latched go from
    /// `private` (its copy of `base`) into the world everyone reads, with
    /// the modified-row counters it moved, and the latches go.
    ///
    /// Only this section could change those tables since `base`, so taking
    /// them whole is exact; everything else comes from the world as it is
    /// now, which other row sections may have moved.
    pub(crate) fn end_rows(&self, private: &World, base: &World, tables: &[String]) {
        let mut st = self.state();
        let current = st
            .world
            .take()
            .expect("a row section leaves the world it shared installed");
        let mut next = (*current).clone();
        drop(current);
        for key in tables {
            if let Some(t) = private.catalog.table_arc_by_key(key) {
                next.catalog.set_table_arc_by_key(key, t);
            }
        }
        let before = base.statistics.modified_counters();
        for (table, n) in private.statistics.modified_counters() {
            if before.get(table) != Some(n) {
                next.statistics.set_modified(table, *n);
            }
        }
        // Rows committed: another transaction's next statement rebases.
        next.commit_epoch = next.commit_epoch.wrapping_add(1);
        st.world = Some(Arc::new(next));
        st.readers -= 1;
        for key in tables {
            st.latched.remove(key);
        }
        self.wake(st);
    }

    /// 9.2.0 (L1) — a reader that has worked out its write latches
    /// `tables` (catalog keys, sorted and distinct) to make it, without
    /// leaving: no write section can run until it does, so nothing it read
    /// has been redefined since. It waits only for row sections holding any
    /// of `tables` — never for a waiting writer, which is itself waiting
    /// for this reader.
    ///
    /// When it is the only one in (no other reader, no row section), it
    /// takes the world as a writer would ([`Latched::Alone`]), so the write
    /// changes the tables in place instead of copying what readers share;
    /// it gives the world back with [`Self::end_latched_alone`]. Otherwise
    /// it gets the world as it is now ([`Latched::Shared`]), whose versions
    /// of `tables` it writes and hands back with [`Self::publish_latched`]
    /// (or [`Self::unlatch`]).
    pub(crate) fn latch(&self, tables: &[String]) -> Latched {
        let mut st = self.state();
        while tables.iter().any(|t| st.latched.contains(t)) {
            st = self.wait(st);
        }
        if st.readers == 1 && st.latched.is_empty() {
            let world = st
                .world
                .take()
                .expect("a reader's world stays installed: no writer runs while it reads");
            st.writer = true;
            st.latched.extend(tables.iter().cloned());
            return Latched::Alone(world);
        }
        st.latched.extend(tables.iter().cloned());
        Latched::Shared(
            st.world
                .clone()
                .expect("a reader's world stays installed: no writer runs while it reads"),
        )
    }

    /// 9.2.0 (L1) — give back the world [`Latched::Alone`] took, with what
    /// was written in it, and release the latches.
    pub(crate) fn end_latched_alone(&self, world: Arc<World>, tables: &[String]) {
        let mut st = self.state();
        st.world = Some(world);
        st.writer = false;
        for key in tables {
            st.latched.remove(key);
        }
        self.wake(st);
    }

    /// 9.2.0 (L1) — put the tables written under [`Self::latch`] into the
    /// world everyone reads, and release their latches.
    pub(crate) fn publish_latched(&self, tables: &[(String, Arc<spg_storage::Table>)]) {
        let mut st = self.state();
        let current = st
            .world
            .take()
            .expect("a reader's world stays installed: no writer runs while it reads");
        let mut next = (*current).clone();
        drop(current);
        for (key, table) in tables {
            next.catalog.set_table_arc_by_key(key, table.clone());
        }
        next.commit_epoch = next.commit_epoch.wrapping_add(1);
        st.world = Some(Arc::new(next));
        for (key, _) in tables {
            st.latched.remove(key);
        }
        self.wake(st);
    }

    /// 9.2.0 (L1) — release latches taken with [`Self::latch`], writing
    /// nothing.
    pub(crate) fn unlatch(&self, tables: &[String]) {
        let mut st = self.state();
        for key in tables {
            st.latched.remove(key);
        }
        self.wake(st);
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
