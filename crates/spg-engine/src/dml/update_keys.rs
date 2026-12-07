//! The checks shared by UPDATE, MERGE and INSERT's conflict updates.

use alloc::vec::Vec;

use spg_storage::{ColumnSchema, StorageError, Value};

use super::{ViewCheck, apply_generated_stored_columns, child_rows};
use crate::{Engine, EngineError, enforce_check_constraints, enforce_not_null};

/// Which checks belong to the statement after its writes.
pub(super) enum UpdateChecks<'a> {
    Now(&'a mut child_rows::Moved),
    AtEnd,
    ForeignKeysAtEnd,
}

impl Engine {
    /// 9.0.3 — every check an UPDATE makes between choosing its rows and
    /// writing them, in PostgreSQL's order: stored generated columns recomputed, outbound foreign
    /// keys, NOT NULL, CHECK, row security, a view's WITH CHECK OPTION, uniqueness, exclusion, and
    /// the inbound foreign-key actions on children.
    ///
    /// Its own method because MERGE's UPDATE action ran none of them: `MERGE … WHEN MATCHED THEN
    /// UPDATE SET v = -1` stored -1 through a `CHECK (v >= 0)` that PostgreSQL 18.6 refuses. One
    /// statement kind with its own copy of a pipeline is how that happened.
    ///
    /// Returns the rows paired with their pre-update values, which the
    /// caller needs for RETURNING and for the FK passes.
    ///
    /// # Errors
    /// Whichever check the rows break, in PostgreSQL's words.
    pub(super) fn check_update_plan(
        &mut self,
        (table_name, qualified): (&str, bool),
        schema_cols: &[ColumnSchema],
        planned: &mut Vec<(usize, Vec<Value<'static>>)>,
        sess: &crate::eval::DmlSession,
        view_check: Option<&ViewCheck>,
        // the order MySQL's ORDER BY writes the rows in, which decides the
        // first to meet a duplicate key; position order otherwise
        order: Option<&[usize]>,
        checks: UpdateChecks<'_>,
    ) -> Result<Vec<(usize, Vec<Value<'static>>, Vec<Value<'static>>)>, EngineError> {
        // v7.37.7(sentori Epic 3 P1)— recompute stored generated columns against each post-UPDATE
        // candidate row, BEFORE FK / CHECK / trigger passes so guards reason about the computed
        // value the same way they would for a literal cell.
        {
            let mut staged: Vec<Vec<Value<'static>>> = planned
                .iter()
                .map(|(_pos, new_vals)| new_vals.clone())
                .collect();
            apply_generated_stored_columns(
                self,
                schema_cols,
                &mut staged,
                self.sess().speaks_mysql,
            )?;
            for ((_pos, new_vals), recomputed) in planned.iter_mut().zip(staged) {
                *new_vals = recomputed;
            }
        }
        if crate::mysql_ignore::ignoring() {
            self.skip_rows_that_break_keys((table_name, qualified), planned, order)?;
        }
        // v7.6.6 — capture pre-update row values for the FK enforcement passes below. `planned`
        // carries new values only; pair them with the old row.
        let (mut plan_with_old, self_fks) = {
            let table = self
                .active_catalog()
                .get_written(table_name, qualified)
                .ok_or_else(|| {
                    EngineError::Storage(StorageError::TableNotFound {
                        name: table_name.into(),
                    })
                })?;
            let with_old: Vec<(usize, Vec<Value<'static>>, Vec<Value<'static>>)> = planned
                .iter()
                .map(|(pos, new_vals)| (*pos, table.rows()[*pos].values.clone(), new_vals.clone()))
                .collect();
            (with_old, table.schema().foreign_keys.clone())
        };
        // The post-update rows, once for every check below (each used to copy them for itself).
        let new_rows: Vec<Vec<Value<'static>>> = planned
            .iter()
            .map(|(_pos, new_vals)| new_vals.clone())
            .collect();
        // the checks find the table by its key: a temporary namesake does not stand in for `public.t`
        let key = self.target_key(table_name, qualified);
        // v7.13.0 — CHECK constraint enforcement on UPDATE (mailrs round-5 G3). Predicates
        // evaluated against the candidate post-UPDATE row; false rejects the UPDATE.
        {
            // v7.39 (read01 round 117) — NOT NULL on the post-update rows, pre-write with PG's
            // `DETAIL: Failing row contains (...)`. Before CHECK, matching PG's ordering.
            enforce_not_null(self.active_catalog(), &key, &new_rows)?;
            enforce_check_constraints(self, &key, &new_rows, Some(sess))?;
            // v7.39 (RLS) Phase 2 — UPDATE WITH CHECK on the post-update rows.
            let schema = self
                .active_catalog()
                .get_written(table_name, qualified)
                .map(spg_storage::Table::schema_shared);
            let cols: &[ColumnSchema] = schema.as_ref().map_or(&[], |s| &s.columns);
            self.rls_check_new_rows(&key, spg_storage::PolicyCmd::Update, cols, &new_rows)?;
            // v7.39 (round 132) — WITH CHECK OPTION on the post-update rows.
            if let Some(check) = view_check {
                self.enforce_view_check(check, &new_rows, cols, table_name)?;
            }
        }
        // moving a row onto a key another transaction holds uncommitted
        // waits for it, as an INSERT does (PG18: waits, then 23505)
        let mut changed_cols: hashbrown::HashSet<usize> = hashbrown::HashSet::new();
        for (_pos, old_vals, new_vals) in &plan_with_old {
            for (i, (o, n)) in old_vals.iter().zip(new_vals.iter()).enumerate() {
                if o != n {
                    changed_cols.insert(i);
                }
            }
        }
        self.wait_for_uncommitted_unique_keys(&key, &new_rows, Some(&changed_cols))?;
        // v7.38 (read01 U1) — UNIQUE / PRIMARY KEY + unique-index enforcement on UPDATE. The
        // pre-image of each updated row is excluded from the existing-key set (see
        // enforce_unique_updates), and only keys whose columns actually changed are scanned.
        {
            let mut deferred = self.uniques_deferred_now(table_name);
            let exclusions = (self.active_catalog().get_written(table_name, qualified))
                .map(|t| t.schema().exclusion_constraints.clone())
                .unwrap_or_default();
            let mut exclusions = self.exclusions_checked_now(&exclusions);
            if matches!(checks, UpdateChecks::AtEnd) {
                self.leave_deferrable_keys(&key, &mut deferred, &mut exclusions);
            }
            crate::constraints::enforce_unique_keys_updates(
                self.active_catalog(),
                &key,
                &crate::mysql_ignore::in_order(planned, order),
                &changed_cols,
                &deferred,
                self.sess().speaks_mysql,
                &self.check_snapshot(),
            )?;
            // v7.39 (round 210) — EXCLUDE constraints on the post-update rows;
            // each updated row's pre-image is excluded from the scan.
            crate::constraints::enforce_exclusion_updates(
                self.active_catalog(),
                &key,
                &exclusions,
                planned,
                &self.check_snapshot(),
            )?;
        }
        let UpdateChecks::Now(moved) = checks else {
            return Ok(plan_with_old);
        };
        self.update_fk_checks(
            table_name,
            self_fks,
            &plan_with_old,
            crate::constraints::ParentKeyView::Planned,
            moved,
        )?;
        if let Some(t) = self.active_catalog().get_by_key(&key) {
            moved.carry_into(t, planned, &mut plan_with_old);
        }
        Ok(plan_with_old)
    }
}
