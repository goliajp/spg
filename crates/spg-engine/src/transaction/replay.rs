//! Writing a transaction's rows again onto tables others committed to
//! meanwhile: its inserts and its deletes, found by the version it stamped
//! them with, replayed onto the newer table.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use spg_storage::row_header::RowId;
use spg_storage::{Catalog, TxWriteSet};

use crate::{Engine, EngineError};

impl Engine {
    /// A REPEATABLE READ or SERIALIZABLE transaction is open here.
    pub(crate) fn keeps_one_snapshot(&self) -> bool {
        (self.current_tx)
            .and_then(|tx| self.tx_catalogs.get(&tx))
            .is_some_and(|st| st.cached_snapshot.is_some())
    }

    /// The one snapshot it keeps, its own writes up to now included.
    pub(crate) fn frozen_snapshot(&self) -> Option<spg_storage::snapshot::Snapshot> {
        let st = self.current_tx.and_then(|tx| self.tx_catalogs.get(&tx))?;
        let mut s = st.cached_snapshot.clone()?;
        s.own_also = self.own_savepoint_versions();
        Some(s)
    }

    /// Replay `ws`, the rows version `v` wrote to table `tname`, onto
    /// `fresh`'s table of that name. `false` when `fresh` has no such
    /// table (another transaction dropped it); a key another transaction
    /// took meanwhile is a serialization failure.
    pub(super) fn replay_tx_writes(
        &self,
        fresh: &mut Catalog,
        tname: &str,
        ws: &mut TxWriteSet,
        pairs: Option<&Vec<(RowId, RowId)>>,
        v: u64,
    ) -> Result<bool, EngineError> {
        let Some(new_t) = fresh.get_by_key_mut(tname) else {
            return Ok(false);
        };
        // v7.37.17 (Phase E4 fix) — RC conflict semantics with
        // UPDATE atomicity: a tombstone whose target was already
        // updated/deleted by a concurrently-committed tx is
        // SKIPPED, and if it was the old half of one of this tx's
        // UPDATEs, the paired new-version insert is dropped too —
        // otherwise the row duplicates. (First-committer-wins
        // approximation of PG's EvalPlanQual re-check: the tx's
        // UPDATE ends up matching zero rows. Recorded delta RD-4: PG
        // re-applies the update to the winner's new version.)
        // A tombstone target absent from the fresh base is NOT a
        // conflict when this same tx inserted it (insert-then-delete
        // in one tx): the replay inserts it first and tombstones it
        // right after, which is exactly PG's "never visible".
        let own_inserted: alloc::collections::BTreeSet<spg_storage::row_header::RowId> =
            ws.inserted.iter().map(|(rid, _)| *rid).collect();
        // 9.0.4 — filter BEFORE the probe, not after. A tombstone
        // naming a row this tx inserted cannot be in the fresh base,
        // so the probe was guaranteed to miss it and pay the exact
        // search for an answer this filter then threw away.
        let foreign: Vec<(spg_storage::row_header::RowId, u32)> = ws
            .tombstoned
            .iter()
            .filter(|(rid, _)| !own_inserted.contains(rid))
            .copied()
            .collect();
        let conflicted: Vec<spg_storage::row_header::RowId> =
            new_t.tombstone_conflicts(&foreign, v);
        if !conflicted.is_empty() {
            // a transaction that keeps its first snapshot cannot take the
            // other's version and go on
            if self.keeps_one_snapshot() {
                return Err(EngineError::SerializationFailure(alloc::format!(
                    "{} row(s) in \"{}\" were deleted or updated by a concurrent transaction",
                    conflicted.len(),
                    spg_sql::namespace::display_key(tname)
                )));
            }
            ws.tombstoned.retain(|(rid, _)| !conflicted.contains(rid));
            if let Some(tp) = pairs {
                let dropped_new: Vec<spg_storage::row_header::RowId> = tp
                    .iter()
                    .filter(|(old, _)| conflicted.contains(old))
                    .map(|(_, new)| *new)
                    .collect();
                ws.inserted.retain(|(rid, _)| !dropped_new.contains(rid));
            }
        }
        // v7.37.17 (E4 r3) — TWO-PHASE replay. Tombstones land
        // first so the tx's UPDATE old-versions are dead in
        // `fresh` BEFORE the unique check (the enforcement
        // helpers skip tombstoned rows) — otherwise an UPDATE's
        // new version false-conflicts with its own old version.
        // Own insert-then-delete tombstones ride in phase 2's
        // writeset instead (their targets don't exist yet).
        let (own_cycle, plain_tombs): (Vec<_>, Vec<_>) = ws
            .tombstoned
            .iter()
            .copied()
            .partition(|(rid, _)| own_inserted.contains(rid));
        let phase1 = spg_storage::TxWriteSet {
            inserted: Vec::new(),
            tombstoned: plain_tombs,
        };
        let leftover = new_t.replay_tx_writeset(&phase1, v);
        debug_assert!(
            leftover.is_empty(),
            "conflicts were pre-filtered; tombstone replay must be clean"
        );
        let _ = new_t;
        // Unique pre-check for the inserts, against the base with
        // this tx's tombstones applied. A concurrently-taken key
        // fails the statement/COMMIT with 40001.
        {
            // v7.39 (read01 round 85) — an insert this tx later tombstoned
            // (INSERT then UPDATE / DELETE of the same row in one tx —
            // `own_cycle`) is a phantom that never becomes visible, so it
            // must NOT enter the uniqueness pre-check. Otherwise `INSERT (6);
            // UPDATE … WHERE id=6` staged BOTH the original {6,60} and the
            // update's new {6,99} as inserts, and the check saw two rows with
            // key 6 and failed the NEXT statement with a spurious duplicate
            // key — losing the row.
            let own_cycle_set: alloc::collections::BTreeSet<spg_storage::row_header::RowId> =
                own_cycle.iter().map(|(rid, _)| *rid).collect();
            let inserted_rows: Vec<Vec<spg_storage::Value<'static>>> = ws
                .inserted
                .iter()
                .filter(|(rid, _)| !own_cycle_set.contains(rid))
                .map(|(_, r)| r.values.clone())
                .collect();
            if !inserted_rows.is_empty()
                && let Some(t_ro) = fresh.get_by_key(tname)
            {
                let ucs = t_ro.schema().uniqueness_constraints.clone();
                if let Err(e) = crate::constraints::enforce_uniqueness_inserts(
                    fresh,
                    tname,
                    &ucs,
                    &inserted_rows,
                    self.sess().speaks_mysql,
                    &self.check_snapshot(),
                ) {
                    return Err(EngineError::SerializationFailure(alloc::format!("{e}")));
                }
                let written = crate::constraints::WrittenRows {
                    set: ws,
                    pairs: pairs.map_or(&[], |p| p),
                };
                if let Err(e) = crate::constraints::enforce_unique_index_merge(
                    fresh,
                    tname,
                    &inserted_rows,
                    &written,
                    self.sess().speaks_mysql,
                    &self.check_snapshot(),
                ) {
                    return Err(EngineError::SerializationFailure(alloc::format!("{e}")));
                }
                // v7.39 (round 210) — EXCLUDE constraints re-validate at
                // commit against the fresh snapshot, same as uniqueness.
                let excls = t_ro.schema().exclusion_constraints.clone();
                if let Err(e) = crate::constraints::enforce_exclusion_inserts(
                    fresh,
                    tname,
                    &excls,
                    &inserted_rows,
                    &self.check_snapshot(),
                ) {
                    return Err(EngineError::SerializationFailure(alloc::format!("{e}")));
                }
            }
        }
        // 9.0.4 — the replayed rows carry their index keys.
        //
        // Without them every expression index and every
        // locale-collated index of the relation drops out of service
        // on the first replayed row, and the next statement rebuilds
        // it from every row. See `Table::replay_tx_writeset_keyed`.
        let named = crate::bind_names::exact_name(fresh, tname);
        let key_functions = crate::expr_index::function_scope(fresh, &named);
        let Some(new_t) = fresh.get_by_key_mut(tname) else {
            return Ok(false);
        };
        let phase2 = spg_storage::TxWriteSet {
            inserted: core::mem::take(&mut ws.inserted),
            tombstoned: own_cycle,
        };
        let keys = match crate::expr_index::ExprKeyPlan::for_table(new_t)? {
            Some(plan) => {
                let cols = new_t.schema().columns.clone();
                let mut out = Vec::with_capacity(phase2.inserted.len());
                for (_, row) in &phase2.inserted {
                    out.push(plan.row_keys(&cols, &row.values, key_functions.as_ref())?);
                }
                Some(out)
            }
            None => None,
        };
        let leftover = new_t.replay_tx_writeset_keyed(&phase2, v, keys.as_deref());
        debug_assert!(leftover.is_empty(), "insert replay must be clean");
        new_t.link_versions(pairs.map_or(&[], |p| p), v);
        Ok(true)
    }

    /// Before the COMMIT of a transaction that works on a copy of the
    /// database (its DDL moved it there): a table it only wrote rows to,
    /// and that others committed rows to meanwhile, becomes theirs plus
    /// its rows again. The copy's table used to be installed as it was,
    /// and every row committed to it since the copy was taken went.
    ///
    /// A table whose structure this transaction changed stays as the copy
    /// has it: changing it took the table's exclusive lock, and the copy
    /// took the committed table when it did (`adopt_table_from`, or this
    /// fold for one it had written rows to), so no one wrote it since.
    /// `only` limits the fold to those tables (the ones a statement is
    /// about to lock exclusively); `None` is every table it wrote, at
    /// COMMIT.
    pub(crate) fn fold_committed_rows_into_copy(
        &mut self,
        only: Option<&[String]>,
    ) -> Result<(), EngineError> {
        if !self.mvcc_inplace {
            return Ok(());
        }
        let Some(tx) = self.current_tx else {
            return Ok(());
        };
        let Some(&v) = self.tx_writer_versions.get(&tx) else {
            return Ok(());
        };
        let Some(st) = self.tx_catalogs.get(&tx) else {
            return Ok(());
        };
        if !st.rebase_poisoned || st.in_place {
            return Ok(());
        }
        let versions: Vec<u64> = st
            .place_savepoints
            .iter()
            .map(|(_, s)| *s)
            .chain([v])
            .collect();
        let mut work = Vec::new();
        for key in st.copy.catalog.dirty_tables() {
            // at COMMIT, a table it locked exclusively is as its copy has
            // it (metadata written in place, a measurement, moves the
            // committed table's pointer without anyone writing a row)
            if only.map_or(st.copy.exclusive_tables.contains(key), |o| !o.contains(key)) {
                continue;
            }
            let (Some(mine), Some(base), Some(now)) = (
                st.copy.catalog.table_arc_by_key(key),
                st.copy.aligned.table_arc_by_key(key),
                self.world.catalog.table_arc_by_key(key),
            ) else {
                continue;
            };
            if Arc::ptr_eq(&base, &now) {
                continue;
            }
            let table_metadata = st.copy.table_metadata.get(key);
            if let Some(edits) = table_metadata {
                if !edits.matches_schema(&mine) {
                    return Err(EngineError::SerializationFailure(alloc::format!(
                        "could not merge metadata with another change to table {key}"
                    )));
                }
            } else if !core::ptr::eq(mine.schema(), base.schema())
                || mine.cluster_index_oid() != base.cluster_index_oid()
            {
                continue;
            }
            let mut ws = TxWriteSet::default();
            for &ver in &versions {
                let part = mine.extract_tx_writeset(ver);
                ws.inserted.extend(part.inserted);
                ws.tombstoned.extend(part.tombstoned);
            }
            // rows it wrote before it moved onto the copy are there already
            let present: BTreeSet<RowId> = now.rowids().iter().copied().collect();
            ws.inserted.retain(|(rid, _)| !present.contains(rid));
            // and so are the marks a savepoint's version left
            let marked: BTreeSet<RowId> = (now.headers().iter().zip(now.rowids().iter()))
                .filter(|(h, _)| h.xmax != v && versions.contains(&h.xmax))
                .map(|(_, rid)| *rid)
                .collect();
            ws.tombstoned.retain(|(rid, _)| !marked.contains(rid));
            work.push((key.clone(), now, ws, mine.cluster_index_oid()));
        }
        if work.is_empty() {
            return Ok(());
        }
        let pairs = st.update_pairs.clone();
        let mut fresh = st.copy.catalog.clone();
        let mut edited_tables = Vec::new();
        let mut taken_in = Vec::new();
        for (key, now, mut ws, cluster_index_oid) in work {
            let mut table = (*now).clone();
            if let (Some(base), Some(mine)) = (
                st.copy.aligned.get_by_key(&key),
                st.copy.catalog.get_by_key(&key),
            ) {
                (table.repeat_promotions(base, mine)).map_err(EngineError::Storage)?;
            }
            fresh.install_table(&key, table);
            if !self.replay_tx_writes(&mut fresh, &key, &mut ws, pairs.get(&key), v)? {
                return Ok(());
            }
            if let Some(edits) = st.copy.table_metadata.get(&key)
                && let Some(table) = fresh.get_by_key_mut(&key)
            {
                edits.apply(table, cluster_index_oid);
                edited_tables.push(key.clone());
            }
            taken_in.push((key, now));
        }
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            for key in edited_tables {
                if let Some(table) = fresh.table_arc_by_key(&key)
                    && let Some(edits) = st.copy.table_metadata.get_mut(&key)
                {
                    edits.set_table_at_edit(table);
                }
            }
            st.copy.catalog = fresh;
            if !taken_in.is_empty() {
                let aligned = Arc::make_mut(&mut st.copy.aligned);
                for (key, now) in taken_in {
                    aligned.set_table_arc_by_key(&key, now);
                }
            }
        }
        Ok(())
    }

    /// A transaction working on a copy of the database is about to change
    /// the structure of tables it holds strong locks on. Each it has not
    /// written is taken as it is committed now: the copy may predate a
    /// change another transaction committed to it — the one this statement
    /// waited for — and changing the old one would put that change out of
    /// the database at this transaction's commit (measured: a UNIQUE the
    /// other transaction added vanished, its COMMIT having said COMMIT).
    pub(crate) fn take_locked_tables_as_committed(
        &mut self,
        keys: &[String],
    ) -> Result<(), EngineError> {
        if keys.is_empty() {
            return Ok(());
        }
        let Some(tx) = self.own_open_tx() else {
            return Ok(());
        };
        let Some(st) = self.tx_catalogs.get_mut(&tx) else {
            return Ok(());
        };
        if st.in_place {
            return Ok(());
        }
        let refresh: Vec<_> = keys
            .iter()
            .filter(|key| {
                let locked = &mut st.copy.exclusive_tables;
                !locked.contains(*key) && locked.insert((*key).clone())
            })
            .cloned()
            .collect();
        self.refresh_locked_tables(&refresh)
    }

    /// The statistics lock admits row writers; only a previous exclusive DDL lock skips refresh.
    pub(crate) fn refresh_metadata_alter_tables(
        &mut self,
        keys: &[String],
    ) -> Result<(), EngineError> {
        let Some(st) = self.own_open_tx().and_then(|tx| self.tx_catalogs.get(&tx)) else {
            return Ok(());
        };
        let refresh: Vec<_> = keys
            .iter()
            .filter(|key| !st.copy.exclusive_tables.contains(*key))
            .cloned()
            .collect();
        self.refresh_locked_tables(&refresh)
    }

    fn refresh_locked_tables(&mut self, keys: &[String]) -> Result<(), EngineError> {
        if keys.is_empty() {
            return Ok(());
        }
        let Some(st) = self
            .own_open_tx()
            .and_then(|tx| self.tx_catalogs.get_mut(&tx))
        else {
            return Ok(());
        };
        if st.in_place {
            return Ok(());
        }
        let mut written = Vec::new();
        for key in keys {
            if st.copy.catalog.dirty_tables().contains(key) {
                written.push(key.clone());
                continue;
            }
            st.copy.catalog.adopt_table_from(&self.world.catalog, key);
            Arc::make_mut(&mut st.copy.aligned).adopt_table_from(&self.world.catalog, key);
        }
        self.fold_committed_rows_into_copy(Some(&written))
    }
}
