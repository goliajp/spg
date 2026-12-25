//! 9.2.0 — state that belongs to the database, not to one connection.
//!
//! Every connection's engine handle holds the same `Arc<Shared>`. What is
//! here is read and written by statements of different connections, so
//! each piece carries its own synchronisation: a [`Lock`] for maps and
//! tables, an atomic for a counter. Nothing here is transactional — a
//! row lock, a statistic or a delivered notification is the same for
//! every snapshot.
//!
//! Lock order: a holder of two of these takes `table_write_stats` before
//! `table_maintenance_stats` (`note_table_write`, `pg_stat_user_tables`),
//! or `exported_snapshots` before `tx_versions` (`SET TRANSACTION SNAPSHOT`);
//! no other pair is ever held at once. A guard is never held across a
//! call back into the engine.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use spg_storage::persistent_btree::PersistentBTreeMap;

mod wal_quarantine;
pub(crate) mod xact_stats;

use crate::sync::Lock;
use crate::{MaintenanceStats, RoutedNotification};

#[derive(Debug, Default)]
pub(crate) struct Shared {
    /// Whether every session is a network client's
    /// ([`crate::Engine::set_serves_clients`]).
    pub(crate) serves_clients: core::sync::atomic::AtomicBool,
    /// v7.37.15 (Phase C.4) — row-level lock table keyed on stable
    /// `(RelId, RowId)`. The in-place write path acquires a tuple lock
    /// before stamping xmax; `exec_commit` / `exec_rollback` release the
    /// whole transaction's locks at its end.
    pub(crate) locks: Lock<crate::locks::LockTable>,
    /// MySQL's `SET GLOBAL TRANSACTION …`, which a MySQL session takes up
    /// when it starts.
    pub(crate) mysql_global_tx: Lock<spg_sql::ast::TransactionModes>,
    /// 9.2.0 — table locks in a strong mode, held or waited for, kept in
    /// step with `locks` under it: while it is 0 a statement outside a
    /// transaction takes no table lock ([`crate::table_locks`]).
    pub(crate) rel_strong: core::sync::atomic::AtomicUsize,
    /// Each session's temporary namespace number, `pg_temp_N`: the lowest free, from 1, kept
    /// until the session ends. Every connection's handle numbers from this one table, so two
    /// sessions never share a namespace.
    pub(crate) temp_numbers: Lock<alloc::collections::BTreeMap<u32, usize>>,
    /// advisory locks, held across sessions (`crate::advisory`)
    pub(crate) advisory_locks: Lock<crate::advisory::Holds>,
    /// snapshots `pg_export_snapshot()` registered, by identifier
    pub(crate) exported_snapshots:
        Lock<alloc::collections::BTreeMap<String, crate::exported_snapshots::Exported>>,
    pub(crate) exported_seq: core::sync::atomic::AtomicU32,
    /// Monotonic counter for `alloc_tx_id`. Starts at 1 — slot 0 is
    /// reserved for `IMPLICIT_TX`.
    pub(crate) next_tx_id: AtomicU64,
    /// v6.5.1 — per-distinct-SQL execution stats, surfaced via the
    /// `spg_stat_query` virtual table; in memory only.
    pub(crate) query_stats: Lock<crate::query_stats::QueryStats>,
    /// v7.39 (round 222) — committed notifications on LISTENed channels,
    /// awaiting a drain by the wire layer ('A' NotificationResponse) or an
    /// embedded caller ([`crate::Engine::take_notifications`]).
    pub(crate) delivered_notifies: Lock<Vec<RoutedNotification>>,
    /// v7.37 (round 884) — what sorts have spilled in this process, for
    /// `pg_stat_database` and for EXPLAIN ANALYZE's `Sort Method`.
    pub(crate) spill_stats: crate::tempstore::SpillStats,
    /// v7.39 (pg_stat knife A) — committed / rolled-back transaction
    /// counters for `pg_stat_database`. Every successful statement
    /// outside a transaction block is one `xact_commit`, SELECTs
    /// included, as in PostgreSQL.
    pub(crate) xact_commit: AtomicU64,
    pub(crate) xact_rollback: AtomicU64,
    /// v7.38 (read01 P3.12) — database-wide row-write counters for
    /// `pg_stat_database` (`tup_inserted` / `tup_updated` /
    /// `tup_deleted`), bumped by the affected-row count of each
    /// successful INSERT / UPDATE / DELETE.
    pub(crate) stat_tup_inserted: AtomicU64,
    pub(crate) stat_tup_updated: AtomicU64,
    pub(crate) stat_tup_deleted: AtomicU64,
    /// When these were last reset; 0 when they never were.
    pub(crate) stats_reset: core::sync::atomic::AtomicI64,
    /// v7.39 (round 192) — per-table DML counters for
    /// `pg_stat_user_tables` (n_tup_ins / n_tup_upd / n_tup_del).
    /// Non-transactional, like PostgreSQL's stats collector: a
    /// rolled-back INSERT still counts. Keyed by the table's catalog key.
    pub(crate) table_write_stats: Lock<BTreeMap<String, (u64, u64, u64)>>,
    /// 9.0.5 — the per-table maintenance counters PostgreSQL 18 reports
    /// in `pg_stat_user_tables`; non-transactional for the same reason.
    pub(crate) table_maintenance_stats: Lock<BTreeMap<String, MaintenanceStats>>,
    /// Each session's counts in its current transaction, by session id.
    pub(crate) xact_stats: Lock<BTreeMap<u32, xact_stats::XactStats>>,
    /// v7.39 (round 735, S14/B3) — per-table change sequence, bumped on
    /// every write entry (INSERT / UPDATE / DELETE / TRUNCATE / COPY /
    /// table-shape DDL). In memory only: after a restart every watermark
    /// comparison misses and the next REFRESH is a full one. A
    /// rolled-back transaction's bump stays, which can only cause an
    /// extra full refresh, never a wrong no-op.
    pub(crate) table_change_seq: Lock<BTreeMap<String, u64>>,
    /// 9.2.0 — the uncommitted unique keys of every open transaction; see
    /// [`crate::unique_wait`].
    pub(crate) unique_claims: Lock<crate::unique_wait::UniqueClaims>,
    /// 9.2.0 — the referenced keys foreign-key checks rely on; see
    /// [`crate::fk_claims`].
    pub(crate) fk_claims: Lock<crate::fk_claims::FkClaims>,
    /// 9.2.0 — who LISTENs on each channel: channel → session ids. A
    /// session's own `listen_channels` is what it answers for; this is
    /// what a NOTIFY from any connection reads to route.
    pub(crate) listeners: Lock<BTreeMap<String, BTreeSet<u32>>>,
    /// 9.2.0 — bumped whenever one session invalidates cached plans that
    /// other sessions may hold (DDL, ANALYZE). A session whose cache saw
    /// an older epoch clears it before the next lookup.
    pub(crate) plan_epoch: AtomicU64,
    /// 9.2.0 — every open transaction, as other connections need to see
    /// it: `in_transaction()`, the DEFERRABLE wait, the prune floor. Kept
    /// by `Engine::publish_tx` / `Engine::remove_tx_state`.
    pub(crate) open_txs: Lock<BTreeMap<crate::TxId, TxSummary>>,
    /// 9.2.0 — the committed database, once the engine that built it has
    /// put it here for every handle (`Engine::detach_world`).
    #[cfg(feature = "std")]
    pub(crate) world: crate::world::WorldLock,
    /// 9.2.0 — every session's settings as they stand outside its open
    /// transaction, as its handle last published them (when it leaves a
    /// section after they changed). A server handing a session to a
    /// follower or a backup reads them here: the session itself lives in
    /// another connection's handle.
    pub(crate) session_images: Lock<BTreeMap<u32, crate::SessionImage>>,
    /// Each session's connection ends, kept out of its image: they are not
    /// settings, and nothing that replays the session needs them.
    pub(crate) endpoints: Lock<BTreeMap<u32, crate::endpoints::Ends>>,
    /// 9.2.0 — the writer versions of transactions in flight and of those
    /// rolled back (see `Engine::begin_writer_version`). It lived in the
    /// committed database, so BEGIN and ROLLBACK, which write it, each
    /// held that database alone.
    pub(crate) tx_versions: Lock<TxVersions>,
    /// 9.2.0 — the statements waiting for a lock, by session
    /// ([`crate::lock_waits`]).
    pub(crate) waits: Lock<BTreeMap<u32, crate::lock_waits::Wait>>,
    /// How many there are, read without the lock by every statement that
    /// asks whether it is one of them.
    pub(crate) waits_len: core::sync::atomic::AtomicUsize,
    /// 9.2.0 — for each statement that waits to run again after matching
    /// rows ([`crate::epq`]), the vacuum floor when it started waiting: the
    /// versions it matched must outlive the wait for it to follow them.
    pub(crate) epq_floors: Lock<BTreeMap<crate::epq::EpqOwner, u64>>,
    /// How many there are, read without the lock at every statement's end.
    pub(crate) epq_floors_len: core::sync::atomic::AtomicUsize,
    /// 9.2.0 — the order transactions committed in, and when each table
    /// was last written by one (see [`CommitLog`]). It lived in the
    /// committed database, so a COMMIT held that database alone to count.
    pub(crate) commits: Lock<CommitLog>,
    /// What crash recovery quarantined in this process
    /// ([`wal_quarantine`]).
    pub(crate) wal_quarantine: Lock<Vec<wal_quarantine::Quarantined>>,
    /// When the host last wrote a checkpoint of this database, in
    /// microseconds since the Unix epoch, and `Engine::control_counters`
    /// then: what PostgreSQL keeps in each data directory's control file.
    pub(crate) last_checkpoint: Lock<Option<(i64, (u32, u64))>>,
}

/// v7.39 (round 552) — commit order, for SERIALIZABLE: a reader asks
/// whether a table it read was written by a transaction that committed
/// after it began. Commit order, not begin order — a transaction that
/// began first can commit last, so the writer version allocated at BEGIN
/// cannot answer "did this change after I read it".
#[derive(Debug, Default)]
pub(crate) struct CommitLog {
    /// Bumped once per successful COMMIT.
    pub(crate) seq: u64,
    /// The commit sequence at which each table was last written.
    pub(crate) table_last: BTreeMap<String, u64>,
    /// For each overlapping transaction, the sources read by committed implicit writers,
    /// indexed by the table each implicit writer changed.
    pub(crate) implicit_dependencies: crate::transaction::tx_reads::ImplicitDependencyLog,
}

impl CommitLog {
    /// Bump the sequence and stamp `tables` as written at it.
    pub(crate) fn stamp<'t>(&mut self, tables: impl IntoIterator<Item = &'t String>) {
        self.seq = self.seq.saturating_add(1);
        for t in tables {
            self.table_last.insert(t.clone(), self.seq);
        }
    }
}

/// Writer versions by what became of their transaction: still running, or
/// rolled back. A version in neither committed (or was never handed out).
#[derive(Debug, Default)]
pub(crate) struct TxVersions {
    /// Handed out, neither committed nor rolled back, with the session
    /// that holds each (`pg_locks` names a transaction by its backend).
    pub(crate) active: BTreeMap<u64, u32>,
    /// Rolled back: rows they stamped stay invisible until vacuum.
    pub(crate) aborted: PersistentBTreeMap<u64, ()>,
    /// The oldest version each transaction keeping a snapshot past the
    /// statement that took it may still need: `Snapshot::oldest_active`.
    pub(crate) held: BTreeMap<crate::TxId, u64>,
}

impl TxVersions {
    /// A table view older than a rollback can still contain its row stamps.
    pub(crate) fn uncommitted(&self) -> impl Iterator<Item = &u64> {
        self.active
            .keys()
            .chain(self.aborted.iter().map(|(v, ())| v))
    }
}

/// 9.2.0 — what another connection may read of an open transaction.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TxSummary {
    /// SERIALIZABLE and not read-only: a DEFERRABLE transaction waits
    /// for these to end before taking its snapshot.
    pub(crate) serializable_rw: bool,
    /// When it began, for `pg_stat_activity.xact_start`.
    pub(crate) xact_start_us: Option<i64>,
}

impl Shared {
    /// What the database kept for session `id`, which has gone.
    pub(crate) fn forget_session(&self, id: u32) {
        self.session_images.lock().remove(&id);
        self.endpoints.lock().remove(&id);
        self.xact_stats.lock().remove(&id);
        // and the tables it held by MySQL's LOCK TABLES
        let mut locks = self.locks.lock();
        locks.release_holds_of(id);
        self.rel_strong
            .store(locks.strong_relation_locks(), Ordering::Release);
    }

    pub(crate) fn new() -> Self {
        Self {
            next_tx_id: AtomicU64::new(1),
            ..Self::default()
        }
    }

    /// A relation's statistics follow it to its new key, as PostgreSQL's
    /// stay with the relation through a rename or a move.
    pub(crate) fn move_table_stats(&self, old: &str, new: &str) {
        let mut writes = self.table_write_stats.lock();
        if let Some(stats) = writes.remove(old) {
            writes.insert(String::from(new), stats);
        }
        let mut maintenance = self.table_maintenance_stats.lock();
        if let Some(stats) = maintenance.remove(old) {
            maintenance.insert(String::from(new), stats);
        }
    }

    /// A dropped relation's statistics go with it, so a later one of its
    /// name starts from zero, as on PostgreSQL.
    pub(crate) fn forget_table_stats(&self, key: &str) {
        self.table_write_stats.lock().remove(key);
        self.table_maintenance_stats.lock().remove(key);
    }

    /// Forget everything a restored snapshot makes stale: the locks and
    /// statistics of the database it replaces.
    pub(crate) fn reset_for_snapshot(&self) {
        *self.locks.lock() = crate::locks::LockTable::new();
        self.rel_strong.store(0, Ordering::Release);
        self.advisory_locks.lock().clear();
        self.table_change_seq.lock().clear();
        self.table_write_stats.lock().clear();
        self.table_maintenance_stats.lock().clear();
        // What belongs to live transactions and sessions of OTHER handles
        // (their claims, their entries among the open transactions, their
        // published settings) stays: the handle installing the snapshot
        // ends only its own transactions (`Engine::install_snapshot`).
        self.plan_epoch.fetch_add(1, Ordering::Relaxed);
    }

    /// A fresh transaction slot id.
    pub(crate) fn alloc_tx_id(&self) -> u64 {
        self.next_tx_id.fetch_add(1, Ordering::Relaxed)
    }
}
