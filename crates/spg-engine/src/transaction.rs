//! Transaction-control execution — BEGIN / COMMIT / ROLLBACK and
//! SAVEPOINT / ROLLBACK TO / RELEASE. Lifted out of `lib.rs` (v7.32
//! engine modularisation). These `impl Engine` methods are dispatched
//! from `Engine::execute` (hence pub(crate)) and drive the engine's
//! transaction + savepoint stack.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::{Engine, EngineError, QueryResult, TxId, TxState};

/// v7.37.17 (Phase E2 — RC rebase) — how a statement interacts with an
/// open transaction's shadow catalog, decided BEFORE dispatch (the
/// statement is moved into the executor). Conservative by default:
/// anything unclassified is `Other`, which degrades the tx to its
/// frozen SI view rather than risking a lossy rebase.
pub(crate) enum TxStmtClass {
    /// BEGIN / COMMIT / ROLLBACK / savepoints / SET TRANSACTION —
    /// transaction plumbing; neither rebases nor records.
    TxControl,
    /// Reads and session-local settings: safe to rebase before, no
    /// write-set impact.
    ReadOnly,
    /// Row DML against one named table (writable CTEs surface every
    /// CTE target too).
    Dml(Vec<String>),
    /// Everything else (DDL, COPY, unclassified) — poisons the rebase.
    Other,
}

/// Classify for the RC rebase. SELECTs with data-modifying CTEs count
/// as DML against each CTE target (PG runs them in the same tx).
/// v7.39 (round 552) — the tables a statement READS.
///
/// SPG's SERIALIZABLE was Snapshot Isolation: it caught two
/// transactions writing the same row (first-committer-wins, PG's
/// message and PG's outcome) and did NOT catch write skew, where each
/// reads what the other writes and both commit. Measured, the classic
/// case destroyed its invariant —
///
/// ```text
///     both doctors go off call, each having seen the other on call
///     PG18  T2 aborts 40001, one stays on call     SPG  both commit, none does
/// ```
///
/// — an outcome no serial order can produce. Detecting it needs the
/// READ set, which nothing recorded.
pub(crate) fn read_tables_of(stmt: &spg_sql::ast::Statement) -> Vec<String> {
    use spg_sql::ast::Statement as S;
    let mut out = Vec::new();
    match stmt {
        S::Select(sel) => from_select(sel, &mut out),
        // A write reads what it filters on, and PG's SIREAD covers that
        // too — an UPDATE … WHERE is a read of the rows it scanned.
        S::Update(u) => out.push(u.table.clone()),
        S::Delete(d) => out.push(d.table.clone()),
        S::Insert(i) => {
            if let Some(sel) = &i.select_source {
                from_select(sel, &mut out);
            }
        }
        _ => {}
    }
    out.retain(|t| !t.starts_with("__spg_"));
    out
}

/// 9.2.0 — [`read_tables_of`] for a SELECT, without wrapping it.
pub(crate) fn read_tables_of_select(sel: &spg_sql::ast::SelectStatement) -> Vec<String> {
    let mut out = Vec::new();
    from_select(sel, &mut out);
    out.retain(|t| !t.starts_with("__spg_"));
    out
}

fn from_select(sel: &spg_sql::ast::SelectStatement, out: &mut Vec<String>) {
    if let Some(from) = &sel.from {
        for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
            if !t.name.is_empty() {
                out.push(t.name.clone());
            }
            if let Some(body) = &t.lateral_subquery {
                from_select(body, out);
            }
        }
    }
    for (_, peer) in &sel.unions {
        from_select(peer, out);
    }
    for c in &sel.ctes {
        if let spg_sql::ast::CteBody::Select(b) = &c.body {
            from_select(b, out);
        }
    }
}

pub(crate) fn classify_stmt_for_tx(stmt: &spg_sql::ast::Statement) -> TxStmtClass {
    use spg_sql::ast::{CteBody, Statement as S};
    let cte_targets = |ctes: &[spg_sql::ast::Cte]| -> Option<Vec<String>> {
        let mut targets = Vec::new();
        for c in ctes {
            match &c.body {
                CteBody::Select(_) => {}
                CteBody::Insert(i) => targets.push(i.table.clone()),
                CteBody::Update(u) => targets.push(u.table.clone()),
                CteBody::Delete(d) => targets.push(d.table.clone()),
                CteBody::Merge(m) => targets.push(m.target.clone()),
            }
        }
        Some(targets)
    };
    match stmt {
        S::Begin(_)
        | S::Commit
        | S::Rollback
        | S::Savepoint(_)
        | S::RollbackToSavepoint(_)
        | S::ReleaseSavepoint(_)
        | S::SetTransaction { .. }
        // 9.2.0 — it takes locks and writes nothing; it runs alone, since
        // it may take a mode that holds back other statements.
        | S::LockTable { .. } => TxStmtClass::TxControl,
        S::Select(sel) => match cte_targets(&sel.ctes) {
            Some(t) if t.is_empty() => TxStmtClass::ReadOnly,
            Some(t) => TxStmtClass::Dml(t),
            None => TxStmtClass::Other,
        },
        S::Insert(i) => {
            let mut t = alloc::vec![i.table.clone()];
            match cte_targets(&i.ctes) {
                Some(more) => t.extend(more),
                None => return TxStmtClass::Other,
            }
            TxStmtClass::Dml(t)
        }
        S::Update(u) => {
            let mut t = alloc::vec![u.table.clone()];
            match cte_targets(&u.ctes) {
                Some(more) => t.extend(more),
                None => return TxStmtClass::Other,
            }
            TxStmtClass::Dml(t)
        }
        S::Delete(d) => {
            let mut t = alloc::vec![d.table.clone()];
            match cte_targets(&d.ctes) {
                Some(more) => t.extend(more),
                None => return TxStmtClass::Other,
            }
            TxStmtClass::Dml(t)
        }
        // 9.2.0 — row DML on its target, now that its DELETE branch
        // tombstones in place as a DELETE does. As `Other` it held no
        // RowExclusive lock, was left out of the tables a transaction
        // wrote (so COMMIT checked no deferred constraint and stamped no
        // SERIALIZABLE conflict for it), and moved an in-place
        // transaction onto a copy, losing its savepoints.
        S::Merge(m) => match cte_targets(&m.ctes) {
            Some(mut t) => {
                t.push(m.target.clone());
                TxStmtClass::Dml(t)
            }
            None => TxStmtClass::Other,
        },
        // v7.39 (round 495) — the SET family is SESSION state, not catalog
        // data, so it cannot invalidate a write-set replay and must not
        // poison the rebase.
        //
        // It used to fall to the catch-all below, and the consequence was
        // measured: `BEGIN ISOLATION LEVEL REPEATABLE READ; SET …; UPDATE
        // …; COMMIT` skipped the Phase E3 merge and installed its shadow
        // wholesale, deleting whatever another session had committed
        // meanwhile — the round-494 defect reached through a different
        // gate. PG18 keeps both writes (`iso_matrix` M5).
        S::SetParameter { .. }
        | S::SetParameterList(_)
        | S::SetUserVars(..)
        | S::SetRole(_)
        | S::ShowTables
        | S::ShowDatabases
        | S::ShowCreateTable { .. }
        | S::ShowIndexes { .. }
        | S::ShowStatus
        | S::ShowVariables
        | S::ShowProcesslist
        | S::ShowColumns { .. }
        | S::ShowUsers
        // v7.40.12 — `SHOW <param>`, `RESET <param>` and `LOCK TABLE`
        // were missing from this list, so they fell to `Other` and
        // POISONED the RC rebase: a plain `SHOW work_mem` inside a
        // transaction cost that transaction its rebase for the rest of
        // its life. None of the three writes a row.
        | S::ShowParameter(_)
        | S::ResetParameter(_)
        | S::Explain { .. }
        | S::Empty => TxStmtClass::ReadOnly,
        _ => TxStmtClass::Other,
    }
}

/// 9.2.0 — a transaction's catalog and roles before one statement; see
/// `Engine::restore_statement_image`.
pub(crate) struct StatementImage {
    pub(crate) catalog: spg_storage::Catalog,
    pub(crate) users: Option<crate::users::UserStore>,
}

/// 9.2.0 — what a transaction has done to its session's settings.
///
/// Until 9.2.0 only `SET LOCAL` was undone at the end of a transaction.
/// PostgreSQL undoes a plain `SET` too when the transaction rolls back
/// ("the effects of the SET command disappear when the transaction is
/// rolled back"; the same for `ROLLBACK TO SAVEPOINT`), and keeps it when
/// the transaction commits. SPG kept it either way: after `SET search_path
/// = s1; BEGIN; SET search_path = s2; ROLLBACK` it answered `s2` where
/// PostgreSQL answers `s1`, and the session's later writes went to the
/// other schema.
///
/// Created at the transaction's first change of a setting (or its first
/// savepoint), so a transaction that changes nothing copies nothing.
/// MySQL's variables are not transactional, and a MySQL session's changes
/// are not recorded.
#[derive(Debug, Clone)]
pub(crate) struct TxGucs {
    /// The settings before the transaction changed any: what ROLLBACK
    /// restores.
    before: BTreeMap<String, String>,
    /// The settings the transaction's plain `SET`s leave, without its
    /// `SET LOCAL`s: what COMMIT keeps.
    kept: BTreeMap<String, String>,
    /// Per savepoint: its name, the settings and `kept` when it was made.
    savepoints: Vec<(String, BTreeMap<String, String>, BTreeMap<String, String>)>,
}

impl TxGucs {
    /// The settings before the transaction changed any.
    pub(crate) fn before(&self) -> &BTreeMap<String, String> {
        &self.before
    }
}

impl Engine {
    /// The transaction slot THIS statement runs in, open or not.
    ///
    /// v7.39 — the three `SET LOCAL` writers asked `in_transaction()`,
    /// which is true when ANY connection has a transaction open. On a
    /// server sharing one Engine that made a connection's `SET LOCAL`
    /// depend on what an unrelated connection was doing: measured, the
    /// same two statements on the same connection answered `<NULL>`
    /// alone and `B` while another connection held a transaction, and
    /// the "local" value then outlived the statement that set it. In
    /// the RLS shape — `set_config('app.tenant_id', …, true)` per
    /// request — that is one request's tenant id surviving into the
    /// next. Eighth occurrence of this witness confusion; the check
    /// lives in one place now so a fourth writer cannot repeat it.
    pub(crate) fn own_open_tx(&self) -> Option<TxId> {
        self.current_tx.filter(|t| self.is_tx_open(*t))
    }

    /// This session's transaction's record of its settings, made now if
    /// it has none; `None` outside a transaction block and on the MySQL
    /// dialect.
    fn tx_gucs(&mut self) -> Option<&mut TxGucs> {
        let tx = self.own_open_tx()?;
        if self.in_mysql_dialect() {
            return None;
        }
        let now = self.sess().session_params.clone();
        Some(self.tx_gucs.entry(tx).or_insert_with(|| TxGucs {
            before: now.clone(),
            kept: now,
            savepoints: Vec::new(),
        }))
    }

    /// Apply a `SET LOCAL`: it lasts until the transaction ends.
    ///
    /// Outside a transaction block PG scopes the change to the implicit
    /// single-statement transaction, so it leaves nothing behind — which
    /// is what returning early does.
    pub(crate) fn set_local_param(&mut self, name: String, value: spg_sql::ast::SetValue) {
        if self.own_open_tx().is_none() {
            return;
        }
        let _ = self.tx_gucs(); // record the settings before the first change
        self.set_session_param(name, value);
    }

    /// Apply a plain `SET` (or `set_config(…, false)`): in a transaction
    /// block it is kept at COMMIT and undone at ROLLBACK.
    pub(crate) fn set_param_in_session(&mut self, name: String, value: spg_sql::ast::SetValue) {
        let _ = self.tx_gucs();
        self.set_session_param(name.clone(), value);
        self.keep_setting(&name);
    }

    /// `RESET name` — a plain `SET` to the default.
    pub(crate) fn clear_param_in_session(&mut self, name: &str) {
        let _ = self.tx_gucs();
        self.clear_session_param(name);
        self.keep_setting(name);
    }

    /// `RESET ALL`.
    pub(crate) fn reset_all_in_session(&mut self) {
        let _ = self.tx_gucs();
        self.reset_all_gucs();
        let now = self.sess().session_params.clone();
        if let Some(tx) = self.own_open_tx()
            && let Some(g) = self.tx_gucs.get_mut(&tx)
        {
            g.kept = now;
        }
    }

    /// A plain change to `name` is what COMMIT keeps of it.
    fn keep_setting(&mut self, name: &str) {
        let Some(tx) = self.own_open_tx() else {
            return;
        };
        let key = name.to_ascii_lowercase();
        let now = self.sess().session_params.get(&key).cloned();
        if let Some(g) = self.tx_gucs.get_mut(&tx) {
            match now {
                Some(v) => g.kept.insert(key, v),
                None => g.kept.remove(&key),
            };
        }
    }

    /// COMMIT: the settings the plain `SET`s left; `SET LOCAL`s end.
    pub(crate) fn commit_tx_gucs(&mut self, tx_id: TxId) {
        if let Some(g) = self.tx_gucs.remove(&tx_id) {
            // The before-values the image outside the transaction was
            // made of are gone: the settings as they stand are it now.
            self.sess_settings_mut();
            self.install_settings(&g.kept);
        }
    }

    /// ROLLBACK (and a COMMIT that fails): the settings before the
    /// transaction changed any.
    pub(crate) fn rollback_tx_gucs(&mut self, tx_id: TxId) {
        if let Some(g) = self.tx_gucs.remove(&tx_id) {
            self.sess_settings_mut();
            self.install_settings(&g.before);
        }
    }

    /// The settings `target` holds, through `set_session_param` /
    /// `clear_session_param` so their side effects (foreign_key_checks,
    /// the escape-mode plan-cache flush, the search path) happen as for
    /// the statement that set them.
    fn install_settings(&mut self, target: &BTreeMap<String, String>) {
        let now = self.sess().session_params.clone();
        for (k, v) in target {
            if now.get(k) != Some(v) {
                self.set_session_param(k.clone(), spg_sql::ast::SetValue::String(v.clone()));
            }
        }
        for k in now.keys() {
            if !target.contains_key(k) {
                self.clear_session_param(k);
            }
        }
    }

    /// v7.37.17 (Phase E2) — READ COMMITTED per-statement rebase: move
    /// the open RC tx's shadow onto the LATEST committed catalog and
    /// replay the tx's own write-set (identified by its writer version —
    /// see phase-e-read-committed-design.md route α). Runs before every
    /// non-tx-control statement; no-op unless: an explicit tx is open,
    /// its isolation caches no snapshot (RC/RU — RR/SER keep their
    /// frozen view), no DDL poisoned it, and at least one statement
    /// already ran (the BEGIN-time clone IS the latest base for the
    /// first). Replay conflicts (a row this tx tombstoned that another
    /// committed tx already removed) are skipped — PG's RC semantics;
    /// RR/SER never reach here and get serialization_failure at COMMIT
    /// instead (Phase E3). A touched table missing from the fresh base
    /// (concurrent DROP) aborts the rebase and keeps the frozen view.
    /// Returns `Err(SerializationFailure)` when the tx's INSERTed
    /// unique keys collide with a concurrently-committed writer (E4
    /// round 3): the tx's insert already ran against its old view and
    /// can't be un-run, so the statement (or COMMIT) fails with 40001
    /// and the client retries — first-committer-wins, like the FK path.
    pub(crate) fn maybe_rc_rebase(&mut self) -> Result<(), EngineError> {
        // Gate-off (legacy physical-delete) writes carry NO version
        // stamps, so the write-set is unextractable — a rebase would
        // silently lose the tx's own writes. Keep the frozen SI view,
        // which IS the legacy behaviour.
        if !self.mvcc_inplace {
            return Ok(());
        }
        let Some(tx_id) = self.current_tx else {
            return Ok(());
        };
        let Some(state) = self.tx_catalogs.get(&tx_id) else {
            return Ok(());
        };
        // 7.38.1 S2.1 — the old `stmts_run == 0` early-out assumed a
        // fresh shadow has nothing to fold; false once the base moved
        // between BEGIN and the first statement (the row-lock wait
        // makes that window ROUTINE: the first statement retries after
        // the holder's COMMIT). The epoch gate below already answers
        // "did the base move" exactly, and costs nothing when it
        // did not.
        // 9.2.0 (N4) — an in-place transaction has no copy to rebase: it
        // reads the committed database itself.
        if state.cached_snapshot.is_some() || state.rebase_poisoned || state.in_place {
            return Ok(());
        }
        // r196 — epoch gate: nothing committed to the base since this
        // tx's last rebase (or its BEGIN), so the rebase — whose
        // write-set extraction full-scans every touched table — would
        // fold nothing. This was ~200 µs per in-tx statement on a
        // 20k-row table (the wire panel's tx_batch 2.8×).
        if state.rebased_at_epoch == self.world.commit_epoch {
            return Ok(());
        }
        let Some(&v) = self.tx_writer_versions.get(&tx_id) else {
            return Ok(());
        };
        // Extract the write-sets from the OLD shadow first (immutable
        // borrows only), then build + install the fresh catalog.
        let mut wsets: Vec<(String, spg_storage::TxWriteSet)> = Vec::new();
        let mut pairs: alloc::collections::BTreeMap<
            String,
            Vec<(
                spg_storage::row_header::RowId,
                spg_storage::row_header::RowId,
            )>,
        > = alloc::collections::BTreeMap::new();
        for tname in &state.touched_tables {
            if let Some(old_t) = state.catalog.get(tname) {
                let ws = old_t.extract_tx_writeset(v);
                if !ws.is_empty() {
                    wsets.push((tname.clone(), ws));
                }
            }
            if let Some(p) = state.update_pairs.get(tname) {
                pairs.insert(tname.clone(), p.clone());
            }
        }
        let mut fresh = self.world.catalog.clone();
        for (tname, ws) in &mut wsets {
            let Some(new_t) = fresh.get_mut(tname) else {
                // Concurrently dropped — a rebase would lose this tx's
                // writes; keep the frozen shadow for this statement.
                return Ok(());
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
                ws.tombstoned.retain(|(rid, _)| !conflicted.contains(rid));
                if let Some(tp) = pairs.get(tname.as_str()) {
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
                    && let Some(t_ro) = fresh.get(tname.as_str())
                {
                    let ucs = t_ro.schema().uniqueness_constraints.clone();
                    if let Err(e) = crate::constraints::enforce_uniqueness_inserts(
                        &fresh,
                        tname,
                        &ucs,
                        &inserted_rows,
                        self.sess().speaks_mysql,
                        &self.check_snapshot(),
                    ) {
                        return Err(EngineError::SerializationFailure(alloc::format!("{e}")));
                    }
                    if let Err(e) = crate::constraints::enforce_unique_index_inserts(
                        &fresh,
                        tname,
                        &inserted_rows,
                        self.sess().speaks_mysql,
                        &self.check_snapshot(),
                    ) {
                        return Err(EngineError::SerializationFailure(alloc::format!("{e}")));
                    }
                    // v7.39 (round 210) — EXCLUDE constraints re-validate at
                    // commit against the fresh snapshot, same as uniqueness.
                    let excls = t_ro.schema().exclusion_constraints.clone();
                    if let Err(e) = crate::constraints::enforce_exclusion_inserts(
                        &fresh,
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
            let key_functions = crate::expr_index::function_scope(&fresh, Some(tname.as_str()));
            let Some(new_t) = fresh.get_mut(tname) else {
                return Ok(());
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
        }
        let mut replaced = None;
        if let Some(st) = self.tx_catalogs.get_mut(&tx_id) {
            // r1059 — the shadow's dirty window must keep meaning
            // "changed by THIS tx": `fresh` is a base clone carrying
            // the base's whole never-cleared history (observed live:
            // every table in the database), which turns the poisoned-
            // commit dirty-table merge into a wholesale install.
            let own_dirty = st.catalog.dirty_tables().clone();
            fresh.clear_dirty_tables();
            for n in &own_dirty {
                fresh.mark_table_dirty(n);
            }
            replaced = Some(core::mem::replace(&mut st.catalog, fresh));
            // r196 — this rebase folded everything up to the current
            // epoch; the next statement skips unless it moves again.
            st.rebased_at_epoch = self.world.commit_epoch;
        }
        if let Some(old) = replaced {
            self.discard_catalog(old);
        }
        Ok(())
    }

    /// v7.37.17 (Phase E4 fix) — record the (old → new) RowId pairs an
    /// in-place UPDATE produced, so the RC rebase can keep the
    /// tombstone+insert halves atomic under write-write conflicts.
    /// No-op outside an explicit transaction.
    pub(crate) fn record_update_pairs(
        &mut self,
        table: &str,
        new_pairs: Vec<(
            spg_storage::row_header::RowId,
            spg_storage::row_header::RowId,
        )>,
    ) {
        if new_pairs.is_empty() {
            return;
        }
        let Some(tx_id) = self.current_tx else { return };
        if let Some(st) = self.tx_catalogs.get_mut(&tx_id) {
            st.update_pairs
                .entry(String::from(table))
                .or_default()
                .extend(new_pairs);
        }
    }

    /// v7.37.17 (Phase E2) — post-dispatch bookkeeping for the RC
    /// rebase: count the statement and record its DML targets (or the
    /// DDL poison flag) on the open tx.
    /// v7.39 (round 552) — remember what a SERIALIZABLE tx has read.
    /// Only that level pays for it; RR and RC keep their old paths.
    pub(crate) fn record_tx_reads(&mut self, tables: Vec<String>) {
        let Some(tx_id) = self.current_tx else { return };
        if tables.is_empty() {
            return;
        }
        if let Some(st) = self.tx_catalogs.get_mut(&tx_id)
            && st.serializable
        {
            for t in tables {
                st.read_tables.insert(t);
            }
        }
    }

    /// The read/write antidependency Snapshot Isolation cannot see.
    ///
    /// PG's message, measured: `could not serialize access due to
    /// read/write dependencies among transactions`, with a DETAIL naming
    /// the pivot and the HINT `The transaction might succeed if retried.`
    /// The message is PG's word for word — a client may match it — and
    /// the DETAIL says what SPG found: its check is coarser than PG's
    /// pivot analysis (it aborts on the antidependency itself), so it
    /// does not borrow a reason code it did not compute.
    fn serializable_read_conflict(&self, tx_id: crate::TxId) -> Option<String> {
        let st = self.tx_catalogs.get(&tx_id)?;
        if !st.serializable {
            return None;
        }
        let floor = st.begin_commit_seq;
        let commits = self.shared.commits.lock();
        for t in &st.read_tables {
            if commits.table_last.get(t).is_some_and(|v| *v > floor) {
                return Some(alloc::format!(
                    "could not serialize access due to read/write dependencies \
                     among transactions DETAIL: Reason code: {t:?} was written by \
                     a concurrent transaction after this one read it.\nHINT:  The \
                     transaction might succeed if retried."
                ));
            }
        }
        None
    }

    pub(crate) fn record_tx_stmt(&mut self, class: &TxStmtClass, takes_snapshot: bool) {
        let Some(tx_id) = self.current_tx else { return };
        let Some(st) = self.tx_catalogs.get_mut(&tx_id) else {
            return;
        };
        // v7.40.12 — the counter answers exactly one question, "has this
        // transaction taken a snapshot", and a utility statement has
        // not. It used to be bumped by every statement in every class,
        // which over-refused `SET TRANSACTION` after a `SET` or a
        // `SHOW`. `takes_a_snapshot` carries the measured list.
        if takes_snapshot {
            st.stmts_run = st.stmts_run.saturating_add(1);
        }
        match class {
            TxStmtClass::TxControl | TxStmtClass::ReadOnly => {}
            TxStmtClass::Dml(tables) => {
                for t in tables {
                    st.touched_tables.insert(t.clone());
                }
            }
            TxStmtClass::Other => {
                st.rebase_poisoned = true;
            }
        }
    }

    /// v7.37.17 (Phase E2) — poison the open tx's rebase from inside an
    /// executor: used by writes whose shadow effect is NOT expressible
    /// as a versioned row write-set (today: the cold-tier locator
    /// shadow a PK-targeted DELETE performs). The tx keeps its frozen
    /// SI view for the rest of its life — never silently loses a write.
    pub(crate) fn poison_tx_rebase(&mut self) {
        let Some(tx_id) = self.current_tx else { return };
        if let Some(st) = self.tx_catalogs.get_mut(&tx_id) {
            st.rebase_poisoned = true;
        }
    }

    pub(crate) fn exec_begin(
        &mut self,
        modes: spg_sql::ast::TransactionModes,
    ) -> Result<QueryResult, EngineError> {
        let isolation = modes.isolation;
        let tx_id = self
            .current_tx
            .ok_or_else(|| EngineError::NoActiveTransaction)?;
        if self.tx_catalogs.contains_key(&tx_id) {
            return Err(EngineError::TransactionAlreadyOpen);
        }
        // v7.39 (read01 round 118, B3) — `BEGIN ISOLATION LEVEL …` applies the
        // level for THIS transaction (PG scopes it to the block, reverting to
        // the default at COMMIT/ROLLBACK). Set it before the RR/SER snapshot is
        // cached below so a fresh `BEGIN ISOLATION LEVEL REPEATABLE READ` freezes
        // its view without a preceding `SET TRANSACTION`.
        // v7.39 — and when it does NOT name one, take the session default
        // rather than leaving whatever the previous transaction set.
        self.sess_mut().current_isolation_level =
            isolation.unwrap_or_else(|| self.default_isolation_level());
        // v7.39 — same rule for the read/write mode: what the statement
        // named, else the session default.
        self.sess_mut().current_tx_read_only =
            modes.read_only.unwrap_or_else(|| self.default_read_only());
        // v7.40.12 — and the DEFERRABLE property, which the same clause
        // carries and which was dropped on the floor here.
        self.sess_mut().current_tx_deferrable = modes
            .deferrable
            .unwrap_or_else(|| self.default_deferrable());
        // v7.37.15 Phase C — allocate the tx's writer version FIRST
        // (before caching any snapshot). Concurrent readers that build
        // snapshots between now and COMMIT see this version in
        // `in_progress`, so they don't observe the tx's uncommitted
        // writes. Ordering matters for Phase C.3: `current_snapshot`
        // stamps the reader's own `tx_id` from `tx_writer_versions`, so
        // the version must be registered before the RR/SER snapshot is
        // cached below — otherwise the cached snapshot would carry
        // `tx_id = 0` and the tx would not recognise its own writes.
        let v = self.begin_writer_version();
        self.tx_writer_versions.insert(tx_id, v);
        // v7.37.15 Phase E — cache an MVCC snapshot at BEGIN for
        // REPEATABLE READ / SERIALIZABLE so the tx sees a frozen
        // view across statements. READ COMMITTED (the default)
        // gets None so every statement uses a fresh snapshot.
        let cached_snapshot = match self.sess().current_isolation_level {
            spg_sql::ast::IsolationLevel::RepeatableRead
            | spg_sql::ast::IsolationLevel::Serializable => Some(self.current_snapshot()),
            spg_sql::ast::IsolationLevel::ReadUncommitted
            | spg_sql::ast::IsolationLevel::ReadCommitted => None,
        };
        self.tx_catalogs.insert(
            tx_id,
            TxState {
                deferred_fk_keys: alloc::collections::BTreeMap::new(),
                deferred_uc_tables: alloc::collections::BTreeSet::new(),
                // v7.39 (round 496) — the clone inherits the base's dirty
                // record; clear it so the set means "changed by THIS tx".
                catalog: {
                    let mut c = self.world.catalog.clone();
                    c.clear_dirty_tables();
                    c
                },
                users: None,
                savepoints: Vec::new(),
                opened_implicitly: false,
                // v7.40.12 — the session copies, frozen onto the slot so
                // another connection can read what THIS transaction is.
                isolation: self.sess().current_isolation_level,
                read_only: self.sess().current_tx_read_only,
                deferrable: self.sess().current_tx_deferrable,
                cached_snapshot,
                touched_tables: alloc::collections::BTreeSet::new(),
                read_tables: alloc::collections::BTreeSet::new(),
                serializable: self.sess().current_isolation_level
                    == spg_sql::ast::IsolationLevel::Serializable,
                begin_commit_seq: self.shared.commits.lock().seq,
                // 9.0.4 — the BEGIN statement's own reading, so a
                // transaction replayed from the WAL starts at the
                // instant it started the first time (and `now()`,
                // which answers from the transaction, with it).
                session: self.session_id(),
                xact_start_micros: crate::clock::stmt_start_micros()
                    .or_else(|| self.clock.map(|f| f())),
                shadow_dirty: false,
                aborted: false,
                constraints_deferred: None,
                constraints_deferred_by_name: alloc::collections::BTreeMap::new(),
                rebase_poisoned: false,
                stmts_run: 0,
                update_pairs: alloc::collections::BTreeMap::new(),
                row_redo: false,
                in_place: false,
                place_savepoints: Vec::new(),
                stamped_world: false,
                // r196 — the BEGIN-time clone IS the current base.
                rebased_at_epoch: self.world.commit_epoch,
            },
        );
        self.publish_tx(tx_id);
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    pub(crate) fn exec_commit(&mut self) -> Result<QueryResult, EngineError> {
        // v7.37.17 (Phase E2) — final rebase before the shadow is
        // installed: COMMIT replaces the whole committed catalog with
        // the shadow, so anything committed concurrently AFTER this
        // tx's last statement would be silently overwritten (lost
        // update). The RC rebase folds those commits in first. RR/SER
        // (cached snapshot) and the legacy gate-off world skip this —
        // their commit-time merge/conflict story is Phase E3; the
        // frozen-view overwrite there is the honest pre-E2 behaviour.
        // v7.37.17 (E4 r3) — a unique-key collision surfacing here
        // fails the COMMIT with 40001, rolling the tx back (PG: a
        // failed COMMIT ends the transaction).
        if let Err(e) = self.maybe_rc_rebase() {
            let tx_id = self
                .current_tx
                .ok_or_else(|| EngineError::NoActiveTransaction)?;
            self.abandon_tx(tx_id);
            self.rollback_tx_gucs(tx_id);
            // v7.39 (read01 round 118, B3) — a failed COMMIT ends the tx too.
            self.sess_mut().current_isolation_level = self.default_isolation_level();
            self.sess_mut().current_tx_read_only = self.default_read_only();
            self.sess_mut().current_tx_deferrable = self.default_deferrable();
            // v7.39 (pg_stat knife A) — a failed COMMIT rolls back.
            self.shared
                .xact_rollback
                .fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            return Err(e);
        }
        // v7.38 P0 元机制 A — fires at the commit barrier entry.
        // Represents "this thread is about to take the WAL group
        // commit leader slot" so tests can block here and let a
        // sibling thread arrive (`wal_group_commit_leader_chosen`
        // fires once the slot is taken — see below).
        crate::injection_point!("tx_commit_walgroup_leader_switch", &self.current_tx);
        let tx_id = self
            .current_tx
            .ok_or_else(|| EngineError::NoActiveTransaction)?;
        // v7.39 (round 552) — the read/write antidependency. SPG's
        // SERIALIZABLE was Snapshot Isolation: the write-write check
        // below caught two transactions touching the same row, and
        // nothing caught write skew, where each reads what the other
        // writes and both commit. A failed COMMIT ends the tx, as PG's
        // does.
        if let Some(msg) = self.serializable_read_conflict(tx_id) {
            // 9.2.0 (N4c) — failing ends the transaction, which takes its
            // rows back: alone.
            if self.world.is_shared() {
                return Err(EngineError::NeedsWriteSection);
            }
            let _ = self.exec_rollback();
            return Err(EngineError::SerializationFailure(msg));
        }
        // v7.37.17 (Phase E3) — RR/SER commit-merge + write-write
        // conflict detection. A frozen-view tx COMMIT used to install
        // its shadow over the committed catalog wholesale, silently
        // overwriting everything committed since BEGIN (lost update).
        // Under the in-place gate the tx's writes are identified by its
        // writer version, so instead: extract the write-set, check it
        // against the LATEST base (a tombstone target already gone /
        // re-tombstoned, or an inserted unique key already taken, means
        // a concurrent writer won — PG's first-committer-wins), and on
        // success replay onto a fresh base clone which then installs.
        // A conflict rolls the tx back and raises
        // SerializationFailure (SQLSTATE 40001), matching PG's retry
        // contract. RC txs were already rebased before this call;
        // poisoned / legacy txs keep the wholesale install (recorded).
        if self.mvcc_inplace
            && let Some(st) = self.tx_catalogs.get(&tx_id)
            && st.cached_snapshot.is_some()
            && !st.rebase_poisoned
            && !st.in_place
            && !st.touched_tables.is_empty()
            && let Some(&v) = self.tx_writer_versions.get(&tx_id)
        {
            let mut wsets: Vec<(String, spg_storage::TxWriteSet)> = Vec::new();
            for tname in &st.touched_tables {
                if let Some(old_t) = st.catalog.get(tname) {
                    let ws = old_t.extract_tx_writeset(v);
                    if !ws.is_empty() {
                        wsets.push((tname.clone(), ws));
                    }
                }
            }
            let mut fresh = self.world.catalog.clone();
            let mut conflict: Option<String> = None;
            'merge: for (tname, ws) in &wsets {
                let Some(new_t) = fresh.get_mut(tname) else {
                    conflict = Some(alloc::format!("table {tname:?} was dropped concurrently"));
                    break 'merge;
                };
                // v7.37.17 (E4 r3) — TWO-PHASE merge, mirroring the RC
                // rebase: apply the tx's tombstones FIRST (a target
                // already gone / re-tombstoned by another committed
                // writer is a hard 40001 here — RR never skips), then
                // check the inserts' unique keys against a base where
                // the tx's own old versions are already dead (an
                // UPDATE's new version must not false-conflict with
                // its own old version), then land the inserts.
                let own_inserted: alloc::collections::BTreeSet<spg_storage::row_header::RowId> =
                    ws.inserted.iter().map(|(rid, _)| *rid).collect();
                let hard: Vec<spg_storage::row_header::RowId> = new_t
                    .tombstone_conflicts(&ws.tombstoned, v)
                    .into_iter()
                    .filter(|rid| !own_inserted.contains(rid))
                    .collect();
                if !hard.is_empty() {
                    conflict = Some(alloc::format!(
                        "{} row(s) in {tname:?} were deleted or updated by a concurrent transaction",
                        hard.len()
                    ));
                    break 'merge;
                }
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
                debug_assert!(leftover.is_empty(), "hard conflicts pre-checked");
                let _ = new_t;
                // v7.39 (read01 round 85) — exclude own insert-then-tombstone
                // phantoms from the uniqueness pre-check (see the RC-rebase site
                // above): an INSERT-then-UPDATE of the same key in one tx staged
                // both versions as inserts and false-tripped a duplicate key.
                let own_cycle_set: alloc::collections::BTreeSet<spg_storage::row_header::RowId> =
                    own_cycle.iter().map(|(rid, _)| *rid).collect();
                let inserted_rows: Vec<Vec<spg_storage::Value<'static>>> = ws
                    .inserted
                    .iter()
                    .filter(|(rid, _)| !own_cycle_set.contains(rid))
                    .map(|(_, r)| r.values.clone())
                    .collect();
                if !inserted_rows.is_empty()
                    && let Some(t_ro) = fresh.get(tname)
                {
                    let ucs = t_ro.schema().uniqueness_constraints.clone();
                    if let Err(e) = crate::constraints::enforce_uniqueness_inserts(
                        &fresh,
                        tname,
                        &ucs,
                        &inserted_rows,
                        self.sess().speaks_mysql,
                        &self.check_snapshot(),
                    ) {
                        conflict = Some(alloc::format!("{e}"));
                        break 'merge;
                    }
                    if let Err(e) = crate::constraints::enforce_unique_index_inserts(
                        &fresh,
                        tname,
                        &inserted_rows,
                        self.sess().speaks_mysql,
                        &self.check_snapshot(),
                    ) {
                        conflict = Some(alloc::format!("{e}"));
                        break 'merge;
                    }
                    // v7.39 (round 210) — EXCLUDE constraints re-validate at
                    // commit against the fresh snapshot, same as uniqueness.
                    let excls = t_ro.schema().exclusion_constraints.clone();
                    if let Err(e) = crate::constraints::enforce_exclusion_inserts(
                        &fresh,
                        tname,
                        &excls,
                        &inserted_rows,
                        &self.check_snapshot(),
                    ) {
                        conflict = Some(alloc::format!("{e}"));
                        break 'merge;
                    }
                }
                // 9.0.4 — keys, for the same reason as the RC rebase.
                let key_functions = crate::expr_index::function_scope(&fresh, Some(tname.as_str()));
                let Some(new_t) = fresh.get_mut(tname) else {
                    conflict = Some(alloc::format!("table {tname:?} was dropped concurrently"));
                    break 'merge;
                };
                let phase2 = spg_storage::TxWriteSet {
                    inserted: ws.inserted.clone(),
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
            }
            match conflict {
                Some(detail) => {
                    // Roll the tx back (PG: a failed COMMIT ends the tx).
                    self.abandon_tx(tx_id);
                    self.rollback_tx_gucs(tx_id);
                    return Err(EngineError::SerializationFailure(detail));
                }
                None => {
                    let mut replaced = None;
                    if let Some(st) = self.tx_catalogs.get_mut(&tx_id) {
                        // r1059 — same dirty-window transfer as the RC
                        // rebase above; see that comment.
                        let own_dirty = st.catalog.dirty_tables().clone();
                        fresh.clear_dirty_tables();
                        for n in &own_dirty {
                            fresh.mark_table_dirty(n);
                        }
                        replaced = Some(core::mem::replace(&mut st.catalog, fresh));
                    }
                    if let Some(old) = replaced {
                        self.discard_catalog(old);
                    }
                }
            }
        }
        // v7.39 (round 288) — everything the transaction deferred is
        // checked HERE, before anything installs. A violation fails the
        // COMMIT with the ordinary 23503 wording, and ENDS the
        // transaction: PG's failed COMMIT rolls back, it does not leave
        // the session sitting in an aborted block.
        //
        // 9.2.0 — after the rebase / merge above, against the catalog
        // about to install. It ran first, on the view of the transaction's
        // last statement, so a parent another connection deleted since was
        // still there: measured, `INSERT` a child under a deferred key,
        // another connection deletes the parent, COMMIT installed the
        // orphan (1 child, 0 parents). PostgreSQL 18 fails the COMMIT with
        // 23503.
        //
        // 9.2.0 — a check that waits for another transaction (a parent it
        // is still removing) makes an in-place transaction's COMMIT wait:
        // nothing has been installed yet, and the host runs the COMMIT
        // again once that transaction ends. A copy that was just rebased
        // for this COMMIT cannot wait, and rolls back as for a violation.
        match self.run_deferred_fk_checks() {
            Err(EngineError::LockWouldBlock) if self.own_tx_in_place() => {
                return Err(EngineError::LockWouldBlock);
            }
            // 9.2.0 (N4c) — failing ends the transaction, which takes its
            // rows back: alone, where this runs again and fails the same way.
            Err(_) if self.world.is_shared() => return Err(EngineError::NeedsWriteSection),
            Err(e) => {
                let _ = self.exec_rollback();
                return Err(e);
            }
            Ok(()) => {}
        }
        // v7.37.17 (Phase E4) — FK re-validation against the catalog
        // about to install. A child row this tx inserted references a
        // parent that a CONCURRENTLY-COMMITTED tx deleted: the tx's
        // insert-time FK check passed (the parent was alive in its
        // view) and the parent's delete-time reverse check passed (the
        // child was invisible in the base) — so without this final
        // check the commit would install an orphan (caught by the E4
        // matrix). PG serializes via the child's FOR KEY SHARE row
        // lock and fails the DELETE with 23503; SPG's between-
        // statements model can't retroactively fail that committed
        // DELETE, so the LOSER is this tx — first-committer-wins,
        // consistent with the update-update delta — and integrity
        // holds. RC txs are already rebased; RR/SER just merged.
        //
        // 9.2.0 — only a transaction that worked on a copy. One in place
        // checked each key against the committed tables when it wrote,
        // waiting for writers still changing the parent, and holds its
        // claim on the key until it ends (`fk_claims`): a parent DELETE
        // after its check waits for it. Re-reading its writes here was a
        // scan of each table's row headers once the table's write record
        // no longer held its version (4.8% of the server's CPU in the
        // sentori ingest at c=8, inside COMMIT's write section).
        if self.mvcc_inplace
            && let Some(st) = self.tx_catalogs.get(&tx_id)
            && !st.in_place
            && !st.rebase_poisoned
            && !st.touched_tables.is_empty()
            && let Some(&v) = self.tx_writer_versions.get(&tx_id)
        {
            let mut fk_conflict: Option<String> = None;
            let cat = &st.catalog;
            let versions: Vec<u64> = core::iter::once(v)
                .chain(st.place_savepoints.iter().map(|(_, s)| *s))
                .collect();
            'fk: for tname in &st.touched_tables {
                let Some(t) = cat.get(tname) else {
                    continue;
                };
                // v7.39 (round 288) — DEFERRED constraints are handled by
                // `run_deferred_fk_checks` just above, which re-verifies
                // LIVE rows. This race check works off
                // the insert write-set, so a row inserted and then deleted
                // in the same transaction would still be checked here.
                let fks: Vec<_> = t
                    .schema()
                    .foreign_keys
                    .iter()
                    .filter(|f| {
                        !(f.deferrable && st.constraints_deferred.unwrap_or(f.initially_deferred))
                    })
                    .cloned()
                    .collect();
                if fks.is_empty() {
                    continue;
                }
                let rows: Vec<Vec<spg_storage::Value<'static>>> = versions
                    .iter()
                    .flat_map(|&x| t.extract_tx_writeset(x).inserted)
                    .map(|(_, r)| r.values)
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                // A parent another transaction is still removing is a
                // conflict here too: this COMMIT cannot wait halfway, so it
                // fails as a serialization failure the client retries.
                match crate::constraints::enforce_fk_inserts(
                    cat,
                    tname,
                    &fks,
                    &rows,
                    self.sess().speaks_mysql,
                    &self.check_snapshot(),
                ) {
                    Ok(found) if found.waits.0.is_empty() => {}
                    Ok(_) => {
                        fk_conflict = Some(alloc::format!(
                            "a row \"{tname}\" references is being removed by a transaction still running"
                        ));
                        break 'fk;
                    }
                    Err(e) => {
                        fk_conflict = Some(alloc::format!("{e}"));
                        break 'fk;
                    }
                }
            }
            if let Some(detail) = fk_conflict {
                self.abandon_tx(tx_id);
                self.rollback_tx_gucs(tx_id);
                return Err(EngineError::SerializationFailure(detail));
            }
        }
        // 9.2.0 (S1) — a row-redo transaction's rows, read before anything
        // is installed; one its rows cannot describe fails here, rolled
        // back, rather than committing what its log would not hold.
        if let Err(e) = self.capture_committed_row_changes(tx_id) {
            if self.world.is_shared() {
                return Err(EngineError::NeedsWriteSection);
            }
            self.abandon_tx(tx_id);
            self.rollback_tx_gucs(tx_id);
            return Err(e);
        }
        // 9.2.0 (N4c) — next to readers, an in-place transaction stops
        // here: everything that can refuse the COMMIT has run, and its rows
        // are captured. It ends when the host has logged them
        // (`finish_prepared_commit`), so no transaction waiting for its
        // rows can commit, and be logged, ahead of it.
        if self.world.is_shared() {
            self.prepared_commit = Some(tx_id);
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: true,
            });
        }
        self.finish_commit(tx_id)
    }

    /// The end of a COMMIT that nothing can refuse any more: the
    /// transaction's state goes, anything it installs is installed, its
    /// versions become committed and its locks and claims are released.
    pub(crate) fn finish_commit(&mut self, tx_id: TxId) -> Result<QueryResult, EngineError> {
        let mut state = self
            .remove_tx_state(tx_id)
            .ok_or_else(|| EngineError::NoActiveTransaction)?;
        // 9.2.0 (N4) — savepoints still open commit with the transaction.
        let commit_subs: Vec<u64> = state.place_savepoints.iter().map(|(_, v)| *v).collect();
        // v7.38 P0 元机制 A — TX state has been moved off the
        // `tx_catalogs` map; from the WAL group commit point of
        // view, this thread is now the leader.
        crate::injection_point!("wal_group_commit_leader_chosen", &tx_id);
        // v7.39 (round 494) — a transaction that changed nothing installs
        // nothing.
        //
        // COMMIT replaces the committed catalog with this tx's shadow, and
        // the shadow is a clone taken at BEGIN. Phase E2 folds concurrent
        // commits back in for READ COMMITTED, and Phase E3 merges the
        // write-set for RR/SERIALIZABLE — but E3 is gated on the tx having
        // touched a table, so a READ-ONLY repeatable-read transaction
        // reached this line and installed its stale clone over everything
        // committed since it began.
        //
        // Measured against PG18 over pgwire: session A opens REPEATABLE
        // READ and reads; session B commits an UPDATE; A commits. PG has
        // the new value everywhere afterwards, SPG had the OLD one — for
        // every session, including B itself and connections opened later.
        // B's committed write was gone. (Present in the round-490 image
        // too, so it predates this line of work.)
        //
        // The test is `shadow_dirty`, set wherever a `&mut Catalog` is
        // handed out. The statement classification cannot answer this:
        // `SELECT lo_write(…)` classifies read-only and mutates, which the
        // large-object pins caught when this was first written against
        // `touched_tables`.
        // v7.39 (round 497) — a sequence's counter is shared state that
        // `nextval` advanced on the committed catalog, so the install must
        // not put the transaction's BEGIN-time copy back over it. Saved
        // before the install and restored after, for the sequences that
        // still exist; one the transaction CREATED is absent from the save
        // and keeps the value it was given.
        // v7.37 (round 828) — the role shadow installs on its own
        // terms, not behind `shadow_dirty`: that flag means "a &mut
        // Catalog was handed out", and a transaction whose only DDL
        // was CREATE/ALTER/DROP ROLE or GRANT membership never dirties
        // the catalog — its commit skipped this whole block and the
        // committed roles vanished (measured: count 0 after COMMIT).
        // The shadow exists only if role DDL ran, so this is precise.
        if let Some(shadow) = state.users.take() {
            self.world.users = alloc::sync::Arc::new(shadow);
        }
        let live_counters = self.world.catalog.sequence_counters();
        if state.shadow_dirty {
            // v7.39 (round 496) — a frozen-view tx that could NOT use the
            // row-level merge installs only the tables it changed, not the
            // whole catalog.
            //
            // Phase E3 merges the write-set for RR/SERIALIZABLE, but it is
            // gated on the tx being un-poisoned, and DDL poisons — a
            // write-set replay has no notion of a schema change. So
            // `BEGIN ISOLATION LEVEL REPEATABLE READ; CREATE TABLE …;
            // COMMIT` fell through to installing its BEGIN-time clone and
            // deleted whatever another session had committed meanwhile
            // (`iso_matrix` M6; PG18 keeps both).
            //
            // Restricting the install to `dirty_tables` fixes that whenever
            // the two sessions worked on different tables, which is the
            // shape DDL-plus-traffic actually takes. Where they DID touch
            // the same table this tx still wins it outright — unchanged
            // from before, and recorded rather than claimed fixed.
            // r1059 — poisoned READ COMMITTED txs take this merge too.
            // The gate required `cached_snapshot.is_some()` (RR/SER),
            // so an RC tx poisoned by its own DDL skipped BOTH the
            // rebase (poisoned) and this merge, and the wholesale
            // install below erased every concurrent commit since its
            // shadow diverged — the sqlx gate flaked ~1-in-6 with a
            // neighbour's CREATE TABLE vanishing ("does not exist")
            // or a DROP resurrecting ("already exists"). An RC tx
            // that DID rebase is aligned with the latest base, so the
            // wholesale install stays correct there.
            let table_merge = self.mvcc_inplace && state.rebase_poisoned;
            if table_merge {
                // r1059 (second cut) — merge FROM the shadow, not from
                // the base. The first cut built a base clone and copied
                // the dirty tables over; everything the tx created
                // OUTSIDE the table map — CREATE SEQUENCE, views —
                // vanished at its own COMMIT (round-283 pin caught the
                // sequence). The shadow carries the tx's own DDL of
                // every kind, so it is the side that must survive;
                // relations the tx did NOT touch are pulled from the
                // latest base (or dropped, if a neighbour dropped
                // them). Non-table DDL committed by a NEIGHBOUR while
                // this poisoned tx ran is still overwritten — recorded
                // (MATRIX), strictly narrower than the pre-r1059
                // wholesale install; live sequence VALUES are restored
                // right below via `restore_sequence_counters`.
                let dirty = state.catalog.dirty_tables().clone();
                let mut merged = state.catalog;
                for name in self.world.catalog.table_names() {
                    if !dirty.contains(&name)
                        && let Some(t) = self.world.catalog.get(&name)
                    {
                        merged.install_table(&name, t.clone());
                    }
                }
                for name in merged.table_names() {
                    if !dirty.contains(&name) && self.world.catalog.get(&name).is_none() {
                        merged.drop_table(&name);
                    }
                }
                // 7.38.1 S3.1 (D4, MATRIX #19) — the same reconciliation
                // for the non-table families: a neighbour's CREATE /
                // ALTER / DROP of a sequence, view, matview, enum,
                // domain or composite type used to vanish under this
                // poisoned COMMIT because those live outside the table
                // map. The shadow's per-window dirty record decides,
                // name by name, which side survives.
                merged.merge_nontable_objects_from(&self.world.catalog);
                let old = core::mem::replace(&mut self.world.catalog, merged);
                self.discard_catalog(old);
            } else {
                let old = core::mem::replace(&mut self.world.catalog, state.catalog);
                self.discard_catalog(old);
            }
            self.world.catalog.restore_sequence_counters(&live_counters);
        }
        // v7.37.15 Phase C — mark the writer version this tx
        // allocated as committed so subsequent reader snapshots
        // observe the tx's writes. No-op if the registry never
        // saw a begin (e.g. autocommit-only paths).
        if let Some(v) = self.tx_writer_versions.remove(&tx_id) {
            for &x in commit_subs.iter().chain(core::iter::once(&v)) {
                self.commit_writer_version(x);
                // v7.37.15 Phase C.4 — release the tx's row locks.
                self.release_tx_locks(x);
            }
        }
        // 9.2.0 — and its table locks.
        self.release_session_table_locks();
        // All savepoints become permanent at COMMIT and the stack
        // resets for the next TX (`state.savepoints` is discarded with
        // `state`).
        // v7.38 (read01 P3.19) — SET LOCAL settings expire at the
        // transaction boundary; 9.2.0 — plain SETs stay (see `TxGucs`).
        self.commit_tx_gucs(tx_id);
        // v7.39 (read01 round 118, B3) — a transaction's isolation level is
        // scoped to the block; PG reverts to the default at COMMIT/ROLLBACK.
        self.sess_mut().current_isolation_level = self.default_isolation_level();
        self.sess_mut().current_tx_read_only = self.default_read_only();
        self.sess_mut().current_tx_deferrable = self.default_deferrable();
        // v7.39 (round 552) — bump the commit sequence and stamp every
        // table this tx wrote, so a concurrent SERIALIZABLE reader can
        // tell that what it read has changed since. Commit order is what
        // matters: a tx that began first can commit last.
        {
            let mut commits = self.shared.commits.lock();
            commits.seq = commits.seq.saturating_add(1);
            let seq = commits.seq;
            for t in &state.touched_tables {
                commits.table_last.insert(t.clone(), seq);
            }
        }
        // v7.39 (pg_stat knife A) — one committed transaction.
        self.shared
            .xact_commit
            .fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        // v7.39 (round 218) — cursor lifecycle: non-HOLD cursors close at
        // COMMIT; WITH HOLD ones become held (survive later rollbacks).
        self.cursors_on_commit();
        // v7.39 (round 222) — release the tx's pending NOTIFYs to delivery.
        self.notifies_on_commit();
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }

    /// 9.2.0 (N4) — end transaction `tx_id` without committing: its state
    /// goes, and every writer version it wrote under (its own and its open
    /// savepoints') is taken back and marked aborted, its row locks and
    /// claimed keys released. An in-place transaction's rows are in the
    /// committed tables, so taking them back writes there: where that
    /// cannot happen now (a read section), the transaction is marked failed
    /// instead, and the ROLLBACK or COMMIT that ends it — which runs alone —
    /// takes them back.
    pub(crate) fn abandon_tx(&mut self, tx_id: TxId) {
        let in_place = self
            .tx_catalogs
            .get(&tx_id)
            .is_some_and(|s| s.stamped_world);
        if in_place && !self.world.can_write_committed() {
            if let Some(st) = self.tx_catalogs.get_mut(&tx_id) {
                st.aborted = true;
            }
            return;
        }
        let subs: Vec<u64> = self
            .remove_tx_state(tx_id)
            .map(|s| s.place_savepoints.into_iter().map(|(_, v)| v).collect())
            .unwrap_or_default();
        if let Some(v) = self.tx_writer_versions.remove(&tx_id) {
            let all: Vec<u64> = core::iter::once(v).chain(subs).collect();
            if in_place {
                for &x in &all {
                    self.undo_version_in_world(x);
                }
            }
            for &x in &all {
                self.abort_writer_version(x);
                self.release_tx_locks(x);
            }
        }
        // 9.2.0 — and its table locks.
        self.release_session_table_locks();
    }

    pub(crate) fn exec_rollback(&mut self) -> Result<QueryResult, EngineError> {
        let tx_id = self
            .current_tx
            .ok_or_else(|| EngineError::NoActiveTransaction)?;
        let Some(st) = self.tx_catalogs.get(&tx_id) else {
            return Err(EngineError::NoActiveTransaction);
        };
        // 9.0.3 — the counters the rolled-back transaction moved stay
        // moved, as they do in PostgreSQL: `BEGIN; INSERT; ROLLBACK;`
        // then INSERT gave a serial column id 1 twice where PostgreSQL
        // 18.6 gives 1 then 2. An explicit sequence was already right,
        // because `nextval` writes the base catalog. (An in-place
        // transaction moved the committed counters themselves.)
        if !st.in_place {
            self.world.catalog.carry_counters_from(&st.catalog);
        }
        // v7.37.15 Phase C.2 — mark the writer version ABORTED. Under
        // today's catalog-COW model the shadow catalog never reached
        // self.world.catalog so the tx's rows never hit storage, making this
        // observably equivalent to commit_writer_version; but recording
        // the true terminal state is what Phase C.3's in-place write
        // path needs (a rolled-back version's xmin/xmax stamps stay in
        // place until vacuum, and the abort-aware visibility oracle
        // must hide them). Fixes the long-standing "rollback treated as
        // commit" shortcut here.
        // v7.37.15 Phase C.4 — and release its row locks, so a rolled-back
        // FOR UPDATE never leaves a row locked. 9.2.0 (N4) — an in-place
        // transaction's rows are taken back here too.
        self.abandon_tx(tx_id);
        // savepoints discarded with the TxState
        // v7.38 (read01 P3.19) — SET LOCAL settings expire at ROLLBACK too;
        // 9.2.0 — and so do plain SETs (see `TxGucs`).
        self.rollback_tx_gucs(tx_id);
        // v7.39 (read01 round 118, B3) — isolation reverts to the default at
        // transaction end (see exec_commit).
        self.sess_mut().current_isolation_level = self.default_isolation_level();
        self.sess_mut().current_tx_read_only = self.default_read_only();
        self.sess_mut().current_tx_deferrable = self.default_deferrable();
        // v7.39 (pg_stat knife A) — one rolled-back transaction (a
        // COMMIT inside an aborted tx dispatches here too, like PG).
        self.shared
            .xact_rollback
            .fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        // v7.39 (round 218) — cursor lifecycle: everything not already held
        // by an earlier COMMIT closes with the aborted transaction.
        self.cursors_on_rollback();
        // v7.39 (round 222) — the aborted tx's NOTIFYs vanish.
        self.notifies_on_rollback();
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    pub(crate) fn exec_savepoint(&mut self, name: String) -> Result<QueryResult, EngineError> {
        let tx_id = self
            .current_tx
            .ok_or_else(|| EngineError::NoActiveTransaction)?;
        // 9.2.0 (N4) — an in-place transaction marks a savepoint with a
        // writer version of its own: what is written after it carries that
        // version, so ROLLBACK TO takes back exactly that. A name already
        // in use is shadowed, not dropped — the older savepoint's writes
        // are still the transaction's.
        if self.tx_catalogs.get(&tx_id).is_some_and(|s| s.in_place) {
            let v = self.begin_writer_version();
            if let Some(state) = self.tx_catalogs.get_mut(&tx_id) {
                state.place_savepoints.push((name.clone(), v));
            }
            let settings = self.sess().session_params.clone();
            if let Some(g) = self.tx_gucs() {
                g.savepoints.retain(|(n, ..)| n != &name);
                let kept = g.kept.clone();
                g.savepoints.push((name, settings, kept));
            }
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            });
        }
        let state = self
            .tx_catalogs
            .get_mut(&tx_id)
            .ok_or_else(|| EngineError::NoActiveTransaction)?;
        // PG re-uses an existing savepoint name by dropping the older
        // entry and pushing a fresh one — match that behaviour so
        // application code can `SAVEPOINT sp; ...; SAVEPOINT sp` freely.
        state.savepoints.retain(|(n, ..)| n != &name);
        let snapshot = state.catalog.clone();
        // v7.37 (round 828) — the role shadow rolls back with the
        // subtransaction too, so it is part of the bookmark.
        let users_snapshot = state.users.clone();
        state
            .savepoints
            .push((name.clone(), snapshot, users_snapshot));
        // v7.38 (read01 P3.19) / 9.2.0 — the settings as they stand here,
        // for `ROLLBACK TO` (see `TxGucs`).
        let settings = self.sess().session_params.clone();
        if let Some(g) = self.tx_gucs() {
            g.savepoints.retain(|(n, ..)| n != &name);
            let kept = g.kept.clone();
            g.savepoints.push((name, settings, kept));
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    /// Put the open transaction back where `image` found it, as
    /// `ROLLBACK TO SAVEPOINT` does, and force the next statement's rebase.
    pub(crate) fn restore_statement_image(&mut self, image: StatementImage) {
        let epoch_for_invalidate = self.world.commit_epoch.wrapping_sub(1);
        let Some(tx_id) = self.current_tx else {
            return;
        };
        if let Some(state) = self.tx_catalogs.get_mut(&tx_id) {
            state.catalog = image.catalog;
            state.users = image.users;
            state.rebased_at_epoch = epoch_for_invalidate;
        }
    }

    pub(crate) fn exec_rollback_to_savepoint(
        &mut self,
        name: &str,
    ) -> Result<QueryResult, EngineError> {
        let tx_id = self
            .current_tx
            .ok_or_else(|| EngineError::NoActiveTransaction)?;
        // 9.2.0 (N4) — in place: take back the savepoint's version and every
        // one after it, and mark the savepoint again.
        if self.tx_catalogs.get(&tx_id).is_some_and(|s| s.in_place) {
            let pos = self
                .tx_catalogs
                .get(&tx_id)
                .and_then(|s| s.place_savepoints.iter().rposition(|(n, _)| n == name))
                .ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!("savepoint not found: {name}"))
                })?;
            let gone: Vec<u64> = self
                .tx_catalogs
                .get_mut(&tx_id)
                .map(|s| {
                    s.place_savepoints
                        .split_off(pos)
                        .into_iter()
                        .map(|(_, v)| v)
                        .collect()
                })
                .unwrap_or_default();
            for &v in &gone {
                self.undo_version_in_world(v);
                self.abort_writer_version(v);
                self.release_tx_locks(v);
            }
            let fresh = self.begin_writer_version();
            if let Some(s) = self.tx_catalogs.get_mut(&tx_id) {
                s.place_savepoints.push((String::from(name), fresh));
            }
            if let Some(g) = self.tx_gucs.get_mut(&tx_id)
                && let Some(p) = g.savepoints.iter().rposition(|(n, ..)| n == name)
            {
                g.savepoints.truncate(p + 1);
                let (_, settings, kept) = g.savepoints[p].clone();
                g.kept = kept;
                self.install_settings(&settings);
            }
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            });
        }
        // r196 — captured before the &mut borrow below; forces the
        // next statement's rebase after the shadow restore.
        let epoch_for_invalidate = self.world.commit_epoch.wrapping_sub(1);
        let state = self
            .tx_catalogs
            .get_mut(&tx_id)
            .ok_or_else(|| EngineError::NoActiveTransaction)?;
        let pos = state
            .savepoints
            .iter()
            .rposition(|(n, ..)| n == name)
            .ok_or_else(|| {
                EngineError::Unsupported(alloc::format!("savepoint not found: {name}"))
            })?;
        // The savepoint stays on the stack (PG semantics): a later
        // `RELEASE` or further `ROLLBACK TO` is still allowed. Everything
        // after it is discarded.
        let snapshot = state.savepoints[pos].1.clone();
        let users_snapshot = state.savepoints[pos].2.clone();
        state.savepoints.truncate(pos + 1);
        state.catalog = snapshot;
        // v7.37 (round 828) — roles made after the savepoint go with it.
        state.users = users_snapshot;
        // r196 — the restored shadow predates any rebase that ran
        // after the savepoint; invalidate the epoch gate so the next
        // statement re-folds concurrent commits into it.
        state.rebased_at_epoch = epoch_for_invalidate;
        // v7.38 (read01 P3.19) / 9.2.0 — the settings go back to where
        // they stood at the savepoint, `SET` and `SET LOCAL` alike (they
        // roll back with the subtransaction), and the marks nested under
        // it go.
        if let Some(g) = self.tx_gucs.get_mut(&tx_id)
            && let Some(p) = g.savepoints.iter().rposition(|(n, ..)| n == name)
        {
            g.savepoints.truncate(p + 1);
            let (_, settings, kept) = g.savepoints[p].clone();
            g.kept = kept;
            self.install_settings(&settings);
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    pub(crate) fn exec_release_savepoint(
        &mut self,
        name: &str,
    ) -> Result<QueryResult, EngineError> {
        let tx_id = self
            .current_tx
            .ok_or_else(|| EngineError::NoActiveTransaction)?;
        // 9.2.0 (N4) — in place: the savepoint and those nested in it lose
        // their names; their versions stay the transaction's, and commit
        // with it.
        if let Some(st) = self.tx_catalogs.get_mut(&tx_id)
            && st.in_place
        {
            let pos = st
                .place_savepoints
                .iter()
                .rposition(|(n, _)| n == name)
                .ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!("savepoint not found: {name}"))
                })?;
            for (n, _) in &mut st.place_savepoints[pos..] {
                n.clear();
            }
            if let Some(g) = self.tx_gucs.get_mut(&tx_id)
                && let Some(p) = g.savepoints.iter().rposition(|(n, ..)| n == name)
            {
                g.savepoints.truncate(p);
            }
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            });
        }
        let state = self
            .tx_catalogs
            .get_mut(&tx_id)
            .ok_or_else(|| EngineError::NoActiveTransaction)?;
        let pos = state
            .savepoints
            .iter()
            .rposition(|(n, ..)| n == name)
            .ok_or_else(|| {
                EngineError::Unsupported(alloc::format!("savepoint not found: {name}"))
            })?;
        // RELEASE keeps the work since the savepoint, just discards the
        // bookmark plus everything nested under it.
        state.savepoints.truncate(pos);
        // v7.38 (read01 P3.19) — RELEASE keeps the changes (they survive
        // to the outer transaction), only the bookmarks go.
        if let Some(g) = self.tx_gucs.get_mut(&tx_id)
            && let Some(p) = g.savepoints.iter().rposition(|(n, ..)| n == name)
        {
            g.savepoints.truncate(p);
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }
}

impl crate::Engine {
    /// v7.39 (round 298) — is THIS connection's transaction aborted?
    ///
    /// Autocommit (no open slot) is never aborted: PG rolls back the
    /// single failed statement and the session carries on.
    pub(crate) fn current_tx_aborted(&self) -> bool {
        self.current_tx
            .and_then(|tx| self.tx_catalogs.get(&tx))
            .is_some_and(|st| st.aborted)
    }

    /// Set (or clear) the aborted state of THIS connection's slot.
    pub(crate) fn set_current_tx_aborted(&mut self, on: bool) {
        if let Some(tx) = self.current_tx
            && let Some(st) = self.tx_catalogs.get_mut(&tx)
        {
            st.aborted = on;
        }
    }

    /// 9.2.0 — a statement of `tx` failed while the host waited for it
    /// (a lock timeout, a cancel between retries): the engine only ever
    /// saw it send back `LockWouldBlock`, which leaves nothing behind, so
    /// the failure is recorded here. PostgreSQL aborts the transaction
    /// (measured on 18.6: the COMMIT after a lock timeout rolls back);
    /// MySQL fails the statement alone.
    pub fn abort_after_failed_wait(&mut self, tx: TxId) {
        // 9.2.0 — a table-lock request it was waiting on leaves the queue.
        let in_tx = self.is_tx_open(tx);
        self.withdraw_session_table_locks(in_tx);
        self.clear_epq_after_failed_wait(in_tx.then_some(tx));
        self.end_waiting_statement();
        if self.sess().speaks_mysql {
            return;
        }
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            st.aborted = true;
        }
    }
}

/// v7.40.12 — does this statement take a snapshot?
///
/// PG refuses `SET TRANSACTION ISOLATION LEVEL` (and the DEFERRABLE and
/// read-write halves) once the transaction has taken one, and a
/// UTILITY statement does not take one. The counter this feeds used to
/// be bumped by every statement, which was invisible until the pgwire
/// SHOW shortcut was removed and `SHOW` started reaching the engine:
/// `BEGIN; SHOW work_mem; SET TRANSACTION ISOLATION LEVEL …` then
/// refused where PG answers `SET`. `SET` had been over-counted the
/// whole time — it always reached the engine.
///
/// The list is measured, not read out of PG's source: each statement
/// below was run inside `BEGIN`, followed by the isolation switch, on a
/// live PG 18.6, and these are the ones the switch SURVIVED. Everything
/// else counted, including the ones that look like plumbing —
/// `DISCARD PLANS`, `DEALLOCATE ALL`, `COMMENT ON`, `PREPARE`,
/// `EXPLAIN`, `DECLARE … CURSOR`.
///
/// Savepoints and the transaction verbs never reach here: they are
/// `TxStmtClass::TxControl`, which records nothing.
pub(crate) fn takes_a_snapshot(stmt: &spg_sql::ast::Statement) -> bool {
    use spg_sql::ast::{Statement as S, ValidateOnlyKind as K};
    !matches!(
        stmt,
        // The transaction verbs themselves. They used to be excluded by
        // living in `TxStmtClass::TxControl`, whose arm did no
        // recording; moving the counter out of that match made `BEGIN`
        // bump it, so EVERY transaction looked like it had already run
        // a query. Measured on PG 18.6: `BEGIN; SAVEPOINT sp; SET
        // TRANSACTION ISOLATION LEVEL …` is accepted.
        S::Begin(_)
            | S::Commit
            | S::Rollback
            | S::Savepoint(_)
            | S::RollbackToSavepoint(_)
            | S::ReleaseSavepoint(_)
            | S::SetTransaction { .. }
            | S::SetParameter { .. }
            | S::SetParameterList(_)
            | S::SetUserVars(..)
            | S::SetRole(_)
            | S::ShowParameter(_)
            | S::ResetParameter(_)
            | S::Listen(_)
            | S::Unlisten(_)
            | S::Notify { .. }
            | S::LockTable { .. }
            | S::ValidateOnly {
                kind: K::SessionAuthorization,
                ..
            }
    )
}
