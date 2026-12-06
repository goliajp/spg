//! An INSERT whose target has BEFORE row triggers decides
//! one row at a time, as PostgreSQL 18.6 does: a row's BEFORE
//! INSERT triggers run their SQL as they go, the row is matched against
//! the table as the statement has left it, and it is
//! inserted, or its BEFORE UPDATE triggers fire and the row it collides
//! with is updated, before the next row's triggers fire. A trigger thus
//! counts the rows written before its own, and a row that meets a row the
//! statement already wrote, or one its triggers wrote, fails (21000).
//! Foreign keys, deferrable keys and AFTER row triggers wait for the end of
//! the statement, as they do there.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{OnConflictAction, OnConflictClause};
use spg_storage::{ColumnSchema, ExclusionConstraint, ForeignKeyConstraint};
use spg_storage::{PolicyCmd, Row, StorageError, UniquenessConstraint, Value};

use super::by_row::Target;
use super::{
    InsertApplied, InsertScope, InsertTarget, ViewCheck, apply_generated_stored_columns,
    insert_parsed_rows,
};
use crate::row_trigger_list::Timing;
use crate::{CancelToken, Engine, EngineError, QueryResult};
use crate::{enforce_check_constraints, enforce_fk_inserts, enforce_not_null};

type TriggerDefs = [(spg_storage::FunctionDef, String, String)];

/// What an INSERT has worked out once its rows are parsed.
pub(super) struct Insert<'a> {
    pub(super) target: InsertTarget<'a>,
    pub(super) qualified: bool,
    pub(super) clause: Option<&'a OnConflictClause>,
    pub(super) key: &'a str,
    pub(super) cols: &'a [ColumnSchema],
    pub(super) before: &'a TriggerDefs,
    pub(super) after: &'a TriggerDefs,
    pub(super) cfg: Option<&'a str>,
    pub(super) view_check: Option<&'a ViewCheck>,
    pub(super) fks: Vec<ForeignKeyConstraint>,
    pub(super) uniqueness: &'a [UniquenessConstraint],
    pub(super) exclusions: &'a [ExclusionConstraint],
    pub(super) scope: InsertScope,
}

fn upsert_set(clause: &OnConflictClause) -> Vec<String> {
    match &clause.action {
        OnConflictAction::Update { assignments, .. } => {
            assignments.iter().map(|(c, _)| c.clone()).collect()
        }
        OnConflictAction::Nothing => Vec::new(),
    }
}

fn missing(name: &str) -> EngineError {
    EngineError::Storage(StorageError::TableNotFound { name: name.into() })
}

fn append(all: &mut InsertApplied, one: InsertApplied) {
    all.0.extend(one.0);
    all.1.extend(one.1);
    all.2 += one.2;
    all.3.extend(one.3);
    all.4.extend(one.4);
    all.5.extend(one.5);
    all.6.extend(one.6);
    all.7 = (all.7.0 + one.7.0, all.7.1 + one.7.1);
}

impl Engine {
    /// Whether earlier rows must be in the table when a BEFORE row trigger fires.
    pub(super) fn inserts_by_row(
        &self,
        table: &str,
        clause: Option<&OnConflictClause>,
        before: &TriggerDefs,
    ) -> bool {
        self.writes_by_row(before)
            || clause.is_some_and(|clause| {
                !matches!(clause.action, OnConflictAction::Nothing)
                    && self.writes_by_row(&self.update_triggers(
                        table,
                        "BEFORE",
                        &upsert_set(clause),
                    ))
            })
    }

    pub(super) fn insert_by_row(
        &mut self,
        u: &Insert<'_>,
        rows: Vec<Vec<Value<'static>>>,
    ) -> Result<QueryResult, EngineError> {
        let (table, qualified) = (u.target.table, u.qualified);
        let set = u.clause.map(upsert_set).unwrap_or_default();
        let after_update = u
            .clause
            .map(|_| self.update_triggers(table, "AFTER", &set))
            .unwrap_or_default();
        let before_insert: Vec<_> = u
            .before
            .iter()
            .map(|(fd, when, name)| (fd.clone(), Vec::new(), when.clone(), name.clone()))
            .collect();
        let also_ins = self.also_rules(table, "INSERT");
        let collect = self.collects(table);
        let returning = u.target.returning.is_some()
            || !also_ins.is_empty()
            || collect
            || !u.after.is_empty()
            || !after_update.is_empty();
        let own = self.writer_version_for_current_stmt();
        let functions = crate::expr_index::function_scope(self.active_catalog(), table);
        let horizon = self.version_prune_horizon();
        // every row the statement writes, or its triggers do, lands past here
        let start = (self.active_catalog().get_written(table, qualified))
            .ok_or_else(|| missing(table))?
            .rows()
            .len();
        let uniqueness: Vec<_> = (u.uniqueness.iter())
            .filter(|uc| !uc.deferrable)
            .cloned()
            .collect();
        let exclusions: Vec<_> = (self.exclusions_checked_now(u.exclusions).into_iter())
            .filter(|ex| !ex.deferrable)
            .collect();
        let alias = u.target.alias.unwrap_or(table);
        let sess = self.dml_session();
        let mut applied = InsertApplied::default();
        let (mut inserted, mut plan) = (Vec::new(), Vec::new());
        for values in rows {
            let row = self.fire_row_trigger_list_in(
                None,
                (table, u.cols, &before_insert),
                ("INSERT", Timing::BeforeLive),
                (Some(Row::new(values)), None),
                u.cfg,
                (&mut applied.1, &mut Vec::new()),
            )?;
            let Some(row) = row else {
                continue;
            };
            let mut one = alloc::vec![row.values];
            apply_generated_stored_columns(self, u.cols, &mut one, false)?;
            enforce_not_null(self.active_catalog(), u.key, &one)?;
            enforce_check_constraints(self, u.key, &one, Some(&sess))?;
            self.rls_check_new_rows(u.key, PolicyCmd::Insert, u.cols, &one)?;
            if let Some(check) = u.view_check {
                self.enforce_view_check(check, &one, u.cols, table)?;
            }
            self.wait_for_uncommitted_unique_keys(u.key, &one, None)?;
            let (kept, pending) = if let Some(clause) = u.clause {
                let (kept, pending, ..) =
                    self.resolve_on_conflict_from((u.key, alias, clause), one, None, start)?;
                (kept, pending)
            } else {
                (one, Vec::new())
            };
            let mut pending =
                self.before_upsert_updates(table, (u.cols, &set), u.cfg, pending, (false, true))?;
            for (pos, new, _) in &mut pending {
                let written = (self.active_catalog().get_written(table, qualified))
                    .ok_or_else(|| missing(table))?;
                crate::read_view::untouched(written, *pos, own, "updated")?;
                let mut planned = alloc::vec![(*pos, core::mem::take(new))];
                let target = (table, qualified);
                let checked = self.check_update_plan(
                    target,
                    u.cols,
                    &mut planned,
                    &sess,
                    u.view_check,
                    None,
                    None,
                )?;
                plan.extend(checked);
                *new = planned.swap_remove(0).1;
            }
            let (cat, live) = (self.active_catalog(), self.check_snapshot());
            crate::constraints::enforce_unique_keys_inserts(
                cat,
                u.key,
                &uniqueness,
                &kept,
                false,
                &live,
            )?;
            crate::constraints::enforce_exclusion_inserts(cat, u.key, &exclusions, &kept, &live)?;
            if !pending.is_empty() {
                self.targets_unstamped(table, qualified, pending.iter().map(|p| p.0), own)?;
            }
            inserted.extend(kept.iter().cloned());
            let turns = alloc::vec![0; pending.len()];
            let t = (self.active_catalog_mut().get_written_mut(table, qualified))
                .ok_or_else(|| missing(table))?;
            t.set_prune_horizon(horizon);
            let fns = functions.as_ref();
            let one = insert_parsed_rows(
                t,
                fns,
                own,
                None,
                true,
                kept,
                (pending, turns),
                u.cols,
                returning,
            )?;
            append(&mut applied, one);
        }
        if !matches!(u.scope, InsertScope::MergeAtEnd) {
            self.inserted_keys_hold(table, u.fks.clone(), &inserted)?;
            let t = Target {
                name: table,
                qualified,
                cols: u.cols,
                cfg: u.cfg,
            };
            self.update_ends(&t, &plan, own)?;
        }
        self.fire_fk_before(table, &[], CancelToken::none())?;
        let mut notices = Vec::new();
        self.after_insert_rows(
            (table, u.cols),
            (u.after, &after_update),
            u.cfg,
            &mut applied,
            &mut notices,
        )?;
        self.finish_insert(u.target, &also_ins, u.cols, notices, applied)
    }

    /// The foreign keys of the rows the statement inserted, once all are in.
    pub(super) fn inserted_keys_hold(
        &mut self,
        table: &str,
        fks: Vec<ForeignKeyConstraint>,
        rows: &[Vec<Value<'static>>],
    ) -> Result<(), EngineError> {
        let fks = self.firing_checks(table, fks, 0);
        if fks.is_empty() || rows.is_empty() {
            return Ok(());
        }
        let now = self.immediate_fks(&fks);
        self.note_deferred_fk_rows(table, &fks, rows);
        if now.is_empty() {
            return Ok(());
        }
        let (cat, live) = (self.active_catalog(), self.check_snapshot());
        let found = enforce_fk_inserts(cat, table, &now, rows, self.sess().speaks_mysql, &live)?;
        self.wait_for_versions(&found.waits.0)?;
        self.rely_on_fk_keys(found.relies_on)
    }
}
