//! Row selection and filter scope for a locking SELECT.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectStatement, TableRef};
use spg_storage::Table;
use spg_storage::row_header::RowId;

use super::{LockMode, LockOutcome, WaitPolicy};
use crate::{Engine, EngineError};

struct LockCandidates {
    rows: Vec<(usize, RowId)>,
    skipped: BTreeSet<usize>,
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
impl Engine {
    fn plain_locking_table<'stmt>(
        &self,
        stmt: &'stmt spg_sql::ast::SelectStatement,
    ) -> Option<&'stmt spg_sql::ast::TableRef> {
        let from = stmt.from.as_ref()?;
        let primary = &from.primary;
        (from.joins.is_empty()
            && primary.names_a_relation()
            && (primary.qualified || !stmt.ctes.iter().any(|c| c.name == primary.name))
            && self
                .active_catalog()
                .view_written(&primary.name, primary.qualified)
                .is_none())
        .then_some(primary)
    }

    pub(crate) fn run_locking_prepass(
        &mut self,
        stmt: &spg_sql::ast::SelectStatement,
    ) -> Result<(), crate::EngineError> {
        self.run_locking_prepass_with_policy(stmt, None)
    }

    fn run_locking_prepass_with_policy(
        &mut self,
        stmt: &spg_sql::ast::SelectStatement,
        update_policy: Option<&spg_sql::ast::Expr>,
    ) -> Result<(), crate::EngineError> {
        use spg_sql::ast::{LockStrength as LS, LockWait as LW};
        let Some(lock) = &stmt.locking else {
            return Ok(());
        };
        self.validate_locking_clause(stmt)?;
        if stmt.from.is_none() {
            return Ok(()); // `SELECT 1 FOR UPDATE` — no rows to lock.
        }
        // One plain table is read here directly; anything else — a join, a derived table, a view,
        // a function, a CTE — goes through the pass that asks the query which rows it returned.
        let Some(p) = self.plain_locking_table(stmt) else {
            return self.lock_result_rows(stmt, lock);
        };
        let tname = p.name.clone();
        // taken before the catalog borrow below: it may allocate the statement's writer version
        let stmt_version = self
            .current_tx
            .and_then(|tx| self.tx_writer_versions.get(&tx).copied())
            .unwrap_or_else(|| self.writer_version_for_current_stmt());
        let Some(table) = self.active_catalog().get_written(&tname, p.qualified) else {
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
        // never version 0, which `release_autocommit_stmt_locks` would
        // leave behind and every autocommit statement would share; outside
        // a transaction a statement that waited keeps one identity for all
        // its tries (see `lock_waits`)
        let version = self.lock_identity(stmt_version);
        let rel = table.rel_id();
        let LockCandidates {
            rows: mut picked,
            mut skipped,
        } = self.locking_candidates(stmt, p, table, update_policy)?;
        // Walk in result order, locking until the query's window is full.
        let offset = stmt.offset_literal().unwrap_or(0) as usize;
        let limit = stmt.limit_literal().map(|n| n as usize);
        let want = limit.map(|n| n.saturating_add(offset));
        // 9.2.0 — a run after a wait takes only the rows its first run
        // matched (`epq`); the others are left out of the SELECT too.
        let pick = self.host_pick();
        if let Some(epq) = self.epq_rows(pick, table) {
            let mut kept: alloc::vec::Vec<usize> = picked.iter().map(|p| p.0).collect();
            epq.retain(table, &mut kept, |i| *i);
            let kept: alloc::collections::BTreeSet<usize> = kept.into_iter().collect();
            picked.retain(|(idx, _)| {
                let keep = kept.contains(idx);
                if !keep {
                    skipped.insert(*idx);
                }
                keep
            });
        }
        let matched: alloc::vec::Vec<usize> = picked.iter().map(|p| p.0).collect();
        let mut taken = 0usize;
        for (idx, rid) in &picked {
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
                    self.note_epq_rows(pick, &tname, p.qualified, matched, &e);
                    return Err(e);
                }
                // v7.39 (round 300) — the detector NAMES a victim, and
                // only the victim dies. PG breaks a cycle by aborting
                // one transaction so the other can proceed; erroring on
                // both sides kills work that was never at fault. A
                // non-victim keeps waiting — the victim's rollback
                // releases the row it needs.
                LockOutcome::Deadlock { victim } if victim == version => {
                    return Err(self.deadlock_on_row(rel, *rid, "locking"));
                }
                LockOutcome::Deadlock { .. } => {
                    let e = crate::EngineError::LockWouldBlock;
                    self.note_epq_rows(pick, &tname, p.qualified, matched, &e);
                    return Err(e);
                }
            }
        }
        let key = crate::bind_names::written_key(self.active_catalog(), tname, p.qualified);
        self.lock_skip_rows.push((key, skipped));
        Ok(())
    }

    fn locking_candidates(
        &self,
        stmt: &SelectStatement,
        source: &TableRef,
        table: &Table,
        update_policy: Option<&Expr>,
    ) -> Result<LockCandidates, EngineError> {
        // Reproduce the row choice: visible rows, WHERE, ORDER BY.
        let snap = self.current_snapshot();
        let schema = table.schema_shared();
        let cols: &[spg_storage::ColumnSchema] = &schema.columns;
        let alias = source.alias.as_deref();
        // 9.2.0 — the executor's context, session settings included: a
        // bare one refused `current_setting('app.tenant')` (the round-525
        // sweep's shape), which a FROM subquery's lock now reaches.
        let ctx = self.ev_ctx(cols, alias).with_catalog(self.active_catalog());
        // v7.38.2 (R1) — candidates come from the SAME index-seek
        // machinery the executor uses. The 10:40 tpcc profile put this
        // pre-pass at 64% of the serving thread: every FOR UPDATE
        // walked EVERY visible row through the interpreted evaluator
        // while the execution right after it seeks. A seek result is a
        // candidate superset, so the predicate is still re-checked per
        // candidate — same answers, thousands fewer rows touched.
        let alias_or_name = alias.unwrap_or(&source.name);
        let seeked: Option<alloc::vec::Vec<usize>> = stmt.where_.as_ref().and_then(|pred| {
            crate::index_access::try_index_seek_positions(
                pred,
                cols,
                self.active_catalog(),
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
        let mut picked = Vec::new();
        let visibility = self.rls_select_using_predicate(&source.name, &schema)?;
        let mut skipped = BTreeSet::new();
        let mut push_if_match = |idx: usize| -> Result<(), EngineError> {
            let Some(row) = table.rows().get(idx) else {
                return Ok(());
            };
            for pred in visibility.iter().chain(update_policy) {
                let keep =
                    crate::eval::eval_expr(pred, row, &ctx).map_err(crate::EngineError::Eval)?;
                if !matches!(keep, spg_storage::Value::Bool(true)) {
                    skipped.insert(idx);
                    return Ok(());
                }
            }
            if let Some(pred) = &stmt.where_ {
                let keep =
                    crate::eval::eval_expr(pred, row, &ctx).map_err(crate::EngineError::Eval)?;
                if !matches!(keep, spg_storage::Value::Bool(true)) {
                    return Ok(());
                }
            }
            let Some(rid) = table.rowids().get(idx).copied() else {
                return Ok(());
            };
            picked.push((idx, rid, row));
            Ok(())
        };
        if let Some(positions) = seeked {
            for idx in positions {
                push_if_match(idx)?;
            }
        } else {
            // the statement's own scan is the one seq_scan counts
            for idx in 0..table.rows().len() {
                if table.is_row_visible(idx, &snap) {
                    push_if_match(idx)?;
                }
            }
        }
        let rows = if stmt.order_by.is_empty() {
            picked.into_iter().map(|(idx, rid, _)| (idx, rid)).collect()
        } else {
            let descs: Vec<bool> = stmt.order_by.iter().map(|o| o.desc).collect();
            let mut tagged = Vec::with_capacity(picked.len());
            for (idx, rid, row) in &picked {
                tagged.push((
                    crate::orderby::build_order_keys(&stmt.order_by, row, &ctx)?,
                    *idx,
                    *rid,
                ));
            }
            tagged.sort_by(|a, b| crate::orderby::cmp_multi_key(&a.0, &b.0, &descs));
            tagged.into_iter().map(|(_, idx, rid)| (idx, rid)).collect()
        };
        Ok(LockCandidates { rows, skipped })
    }

    pub(crate) fn exec_cte_select(
        &mut self,
        stmt: &SelectStatement,
        cancel: crate::CancelToken<'_>,
    ) -> Result<crate::QueryResult, EngineError> {
        if stmt.locking.is_none() {
            return self.exec_select_cancel(stmt, cancel);
        }
        self.acl_check_select(stmt)?;
        // only a base-table CTE can check lock privileges and row policies here
        let Some(source) = self.plain_locking_table(stmt) else {
            return self.exec_select_cancel(stmt, cancel);
        };
        let cat = self.active_catalog();
        let key = crate::bind_names::written_key(cat, source.name.clone(), source.qualified);
        let Some(table) = cat.get_written(&source.name, source.qualified) else {
            return self.exec_select_cancel(stmt, cancel);
        };
        if cat.is_statement_table(&key) || crate::partition::ref_has_children(cat, source) {
            return self.exec_select_cancel(stmt, cancel);
        }
        self.require_cte_row_lock(&key, table.schema())?;
        let policy = self.rls_write_using_predicate(&key, spg_storage::PolicyCmd::Update)?;
        self.exec_locking_select(stmt, cancel, policy.as_ref())
    }

    fn require_cte_row_lock(
        &self,
        key: &str,
        schema: &spg_storage::TableSchema,
    ) -> Result<(), EngineError> {
        use spg_storage::priv_bits::UPDATE;
        if !self.acl_holds(key, UPDATE) {
            let roles = self.world.users.effective_roles(self.current_role());
            if !schema
                .columns
                .iter()
                .any(|column| crate::acl::column_privs(column, &roles) & UPDATE != 0)
            {
                return Err(self.relation_denied(key, UPDATE));
            }
        }
        Ok(())
    }

    pub(crate) fn exec_locking_select(
        &mut self,
        stmt: &SelectStatement,
        cancel: crate::CancelToken<'_>,
        update_policy: Option<&Expr>,
    ) -> Result<crate::QueryResult, EngineError> {
        let outer_skips = core::mem::take(&mut self.lock_skip_rows);
        let result = self
            .run_locking_prepass_with_policy(stmt, update_policy)
            .and_then(|()| self.exec_select_cancel(stmt, cancel));
        self.lock_skip_rows = outer_skips;
        result
    }
}
