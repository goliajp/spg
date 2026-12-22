use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, MergeAction, MergeMatched, MergeStatement};
use spg_storage::{ColumnSchema, Row, StorageError, Value};

use super::{
    DELETE_VERB, INSERT_VERB, UPDATE_VERB, ViewCheck, merge_apply, merge_stats, merge_values,
    view_not_updatable_error, view_redirect_checked, view_redirect_to_simple_base,
};
use crate::eval::EvalContext;
use crate::{CancelToken, Engine, EngineError, QueryResult};

pub(crate) fn keeps_unmatched(stmt: &MergeStatement, side: MergeMatched) -> bool {
    stmt.clauses
        .iter()
        .any(|c| c.matched == side && c.action != MergeAction::DoNothing)
}

impl Engine {
    pub(crate) fn exec_merge_cancel(
        &mut self,
        stmt: &spg_sql::ast::MergeStatement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.exec_merge(stmt, cancel, merge_stats::MergeProfile::Off)
            .map(|(result, _)| result)
    }

    pub(crate) fn exec_merge_profiled(
        &mut self,
        stmt: &MergeStatement,
        cancel: CancelToken<'_>,
    ) -> Result<merge_stats::MergeResult, EngineError> {
        self.exec_merge(stmt, cancel, merge_stats::MergeProfile::Stages)
    }

    fn exec_merge(
        &mut self,
        stmt: &MergeStatement,
        cancel: CancelToken<'_>,
        profile: merge_stats::MergeProfile,
    ) -> Result<merge_stats::MergeResult, EngineError> {
        let mut stmt = stmt.clone();
        crate::implicit_alias::bind_merge(self.active_catalog(), &mut stmt);
        if !crate::replay_mode::active() {
            let mysql = self.sess().speaks_mysql;
            crate::operand_types::check_merge(&stmt, self.active_catalog(), mysql)?;
        }
        self.acl_check_merge(&stmt)?;
        // each leading CTE materialises first and resolves as a source
        if !stmt.ctes.is_empty() {
            return self.exec_merge_with_ctes(stmt, cancel, profile);
        }
        self.exec_merge_bound(&stmt, cancel, profile)
    }

    /// A MERGE whose names are bound, its WITH queries made already.
    pub(super) fn exec_merge_bound(
        &mut self,
        stmt: &spg_sql::ast::MergeStatement,
        cancel: CancelToken<'_>,
        profile: merge_stats::MergeProfile,
    ) -> Result<merge_stats::MergeResult, EngineError> {
        let rewritten = self.assign_merge(stmt)?;
        let stmt = rewritten.as_ref().unwrap_or(stmt);
        if stmt.target_name() == stmt.source_name() && !crate::replay_mode::older_release() {
            let msg = alloc::format!(
                "name \"{}\" specified more than once\nDETAIL:  The name is used both as MERGE \
                 target table and data source.",
                stmt.target_name()
            );
            return Err(crate::partition::raised("42712", msg));
        }
        let resolved = self.merge_subqueries(stmt, cancel)?;
        let stmt = &resolved;
        self.bump_table_change(&stmt.target);
        self.check_published_merge(stmt)?;
        // v7.39 (round 148, PG17) — MERGE INTO an auto-updatable view rewrites to the base table:
        // column names map view → base (qualified by the view's alias), the view's WHERE narrows
        // which target rows the merge can see, and a positional INSERT follows the VIEW's column
        // order. v7.39 (round 267) — as above; MERGE reports the verb of its FIRST WHEN clause
        // (measured on PG 18.4) and names MERGE in the HINT instead of offering a rewrite rule.
        if let Err(reason) = view_redirect_checked(self.active_catalog(), &stmt.target) {
            if self.active_catalog().has_view(&stmt.target) {
                let verb = stmt
                    .clauses
                    .iter()
                    .find_map(|c| match c.action {
                        spg_sql::ast::MergeAction::Insert { .. } => Some(&INSERT_VERB),
                        spg_sql::ast::MergeAction::Update { .. } => Some(&UPDATE_VERB),
                        spg_sql::ast::MergeAction::Delete => Some(&DELETE_VERB),
                        _ => None,
                    })
                    .unwrap_or(&INSERT_VERB);
                return Err(view_not_updatable_error(&stmt.target, verb, reason, true));
            }
        }
        if let Some(vr) = view_redirect_to_simple_base(self.active_catalog(), &stmt.target) {
            let mut s = self.merge_over_base(stmt, &vr)?;
            self.bump_table_change(&s.target);
            self.check_merge_targets(&mut s)?;
            let alias = s.target_alias.clone().unwrap_or_default();
            // v7.39 (round 152) — WITH CHECK OPTION rides the merge: the
            // outermost (written) view's own option drives the cascade,
            // and any lower view carrying its OWN option enforces regardless of it (PG, probe P6).
            let written_opt = self
                .active_catalog()
                .view(&stmt.target)
                .map_or(0, |v| v.check_option);
            let filter = vr.where_named(&alias);
            let check = if written_opt != 0 || vr.check_chain.iter().any(|(_, _, o)| *o != 0) {
                Some(ViewCheck {
                    written_opt,
                    chain: vr.check_chain,
                })
            } else {
                None
            };
            return self.exec_merge_filtered(
                &s,
                filter,
                check,
                cancel,
                merge_stats::MergeProfile::Off,
            );
        }
        if let Some(done) = self.merge_into_hierarchy(stmt, cancel, profile)? {
            return Ok(done);
        }
        self.exec_merge_filtered(stmt, None, None, cancel, merge_stats::MergeProfile::Off)
    }

    /// The MERGE executor proper. `target_filter` (the view's WHERE) narrows which target rows the merge can see — rows outside
    /// it are neither matched nor eligible for a BY SOURCE clause, as in PG.
    pub(super) fn exec_merge_filtered(
        &mut self,
        stmt: &spg_sql::ast::MergeStatement,
        target_filter: Option<Expr>,
        view_check: Option<ViewCheck>,
        cancel: CancelToken<'_>,
        profile: merge_stats::MergeProfile,
    ) -> Result<merge_stats::MergeResult, EngineError> {
        let merge_sess = self.dml_session();
        let target_alias = String::from(stmt.target_name());
        let source_alias = String::from(stmt.source_name());
        // v7.36 (cold-tier coverage) — MERGE mutates target rows in place by hot row index.
        // Cold-tier target rows can't be mutated by this path (cold-row mutation is a v7.37 item),
        // so MATCHED clauses would silently skip them — losing the INSERT-or-update semantic. PG
        // and MariaDB never half-apply a MERGE; surface the gap explicitly. v7.39 (round 456) —
        // O(1) predicate first; see the DELETE path.
        if let Some(t) = self.active_catalog().get(&stmt.target)
            && t.has_cold_rows_fast()
            && t.count_cold_locators() > 0
        {
            return Err(EngineError::Unsupported(alloc::format!(
                "MERGE INTO {:?}: cold-tier rows exist on target; \
                 cold-tier mutation by MERGE is a v7.37 candidate. \
                 Run COMPACT and retry.",
                stmt.target
            )));
        }
        let (target_cols, target_rows_snapshot) = {
            let t = self.active_catalog().get(&stmt.target).ok_or_else(|| {
                EngineError::Storage(StorageError::TableNotFound {
                    name: stmt.target.clone(),
                })
            })?;
            // v7.37.15 Phase B — MERGE target snapshot consults visibility so an in-flight delete
            // on the target table is not merged against. Phase B's `current_snapshot()` returns
            // unbounded (every row visible) — behaviour matches pre-v7.37.15 exactly. v7.39 (round
            // 146) — keep each visible row's TRUE storage position. The apply phase feeds
            // update_row / delete_rows storage positions; using the snapshot ordinal instead
            // mutated the wrong rows once dead versions (any prior MVCC update/delete) preceded a
            // target row.
            let snap = self.current_snapshot();
            let cols = t.schema().columns.clone();
            let filter_ctx = self.ev_ctx(&cols, Some(&target_alias));
            let mut rows: Vec<(usize, Row<'static>)> = Vec::new();
            for (pos, r) in t.scan_visible(&snap) {
                if let Some(f) = &target_filter {
                    let seen = self.eval_expr_with_correlated(f, r, &filter_ctx, cancel, None)?;
                    if !crate::eval::predicate_is_true(&seen, "WHERE", false)? {
                        continue;
                    }
                }
                rows.push((pos, r.clone()));
            }
            (cols, rows)
        };
        let merge_values::MergeSource {
            columns: source_cols,
            rows: source_rows,
            member_rows,
            member_names,
        } = if let Some(sub) = &stmt.source_select {
            // v7.37 D.44 — `USING (SELECT …) alias` subquery source: materialise
            // the SELECT and use its result columns/rows as the merge input.
            let QueryResult::Rows { mut columns, rows } = self.exec_select_cancel(sub, cancel)?
            else {
                return Err(EngineError::Unsupported(alloc::format!(
                    "MERGE USING subquery did not return rows"
                )));
            };
            // v7.39 (round 768, F31-D5) — `s(id, v)` renames the source columns positionally (PG's
            // rule; the VALUES lowering names them column1..columnN otherwise).
            for (i, new_name) in stmt.source_column_aliases.iter().enumerate() {
                if let Some(c) = columns.get_mut(i) {
                    c.name = new_name.clone();
                }
            }
            merge_values::MergeSource {
                columns,
                rows,
                member_rows: Vec::new(),
                member_names: Vec::new(),
            }
        } else {
            self.read_merge_source(&stmt.source, cancel, profile)?
        };
        // target_alias.col … source_alias.col …; where no target row is
        // matched, its side is NULL
        let combined_schema: Vec<ColumnSchema> = merge_values::named(&target_alias, &target_cols)
            .chain(merge_values::named(&source_alias, &source_cols))
            .collect();
        let combined_ctx = EvalContext::new(&combined_schema, None)
            .with_session(&merge_sess)
            .with_catalog(self.active_catalog());
        merge_values::check_conditions(stmt, &combined_ctx, target_cols.len())?;
        let rows = merge_values::MergeRows {
            engine: self,
            cols: &target_cols,
            sess: &merge_sess,
            cancel,
        };
        let mut plan =
            super::merge_plan::MergePlan::new(rows, &combined_ctx, stmt.returning.is_some());
        plan.by_source_rows(stmt, &target_rows_snapshot, &source_rows)?;
        plan.by_unmatched_target_rows(
            stmt,
            &target_rows_snapshot,
            &source_alias,
            source_cols.len(),
        )?;
        let (acts, mut ret_records, candidates) = plan.finish();

        // v7.39 (round 152) — WITH CHECK OPTION through a MERGE: every row an UPDATE or INSERT
        // action produces must still satisfy the view chain's quals (DELETE is exempt, as in PG).
        // Checked before anything applies so a violation leaves the table untouched — PG never
        // half-applies a MERGE.
        if let Some(check) = &view_check {
            let pending: Vec<Vec<Value<'static>>> = (acts.iter())
                .filter_map(|a| match a {
                    merge_apply::MergeAct::Update { new, .. } => Some(new.clone()),
                    merge_apply::MergeAct::Insert { vals, .. } => Some(vals.clone()),
                    merge_apply::MergeAct::Delete { .. } => None,
                })
                .collect();
            self.enforce_view_check(check, &pending, &target_cols, &stmt.target)?;
        }
        let target = merge_apply::MergeTarget {
            name: &stmt.target,
            cols: &target_cols,
            sess: &merge_sess,
        };
        let mut stats = self.apply_merge_acts(stmt, &target, acts, &mut ret_records, cancel)?;
        stats.candidates = Some(candidates);
        stats.inputs = Some(merge_stats::MergeInputs {
            source_rows: source_rows.len(),
            source_member_rows: member_rows,
            source_member_names: member_names,
            target_rows: target_rows_snapshot.len(),
        });
        if let Some(items) = &stmt.returning {
            let result = self.build_merge_returning(
                &stmt.target,
                &target_alias,
                &source_alias,
                &target_cols,
                &source_cols,
                ret_records,
                items,
            )?;
            return Ok((result, stats));
        }
        let affected = stats.affected();
        Ok((
            QueryResult::CommandOk {
                affected,
                modified_catalog: affected > 0,
            },
            stats,
        ))
    }
}
