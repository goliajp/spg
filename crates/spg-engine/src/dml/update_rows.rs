//! An UPDATE's writes, the row locks taken before them, and what follows
//! once every row is written: RETURNING, then the keys' actions, AFTER row
//! triggers and the counters. The batch path writes all its rows in one call;
//! the row-by-row path (`by_row`) one row per call.

use alloc::vec::Vec;

use spg_storage::row_header::RowId;
use spg_storage::{ColumnSchema, Row, StorageError, Value};

use super::{not_updated_concurrently, returning, source_rows};
use crate::row_trigger_list::Timing;
use crate::{CancelToken, Engine, EngineError, QueryResult};

/// What an UPDATE's writes leave for its AFTER triggers, RETURNING and counters.
#[derive(Default)]
pub(super) struct Written {
    /// the rows as written, for RETURNING
    pub(super) news: Vec<Vec<Value<'static>>>,
    /// the rows as they were, for RETURNING OLD
    pub(super) olds: Vec<Vec<Value<'static>>>,
    /// the rows a MySQL UPDATE matched, those IGNORE skipped included
    matched: usize,
    written: usize,
    /// the rows whose values changed: MySQL counts those
    changed: usize,
    rid_pairs: Vec<(RowId, RowId)>,
    pub(super) versions: Vec<returning::Version>,
    pub(super) old_versions: Vec<Option<(returning::Version, u64)>>,
    /// each row as it was and as written, when a transition table collects them
    pub(super) transition: Vec<(Vec<Value<'static>>, Vec<Value<'static>>)>,
    after_rows: Vec<(Row<'static>, Row<'static>)>,
}

impl Written {
    pub(super) fn of(matched: usize) -> Self {
        Self {
            matched,
            ..Self::default()
        }
    }
}

/// The rows a finished plan holds, as they were and as written: moved out,
/// for the triggers that read them.
pub(super) fn old_and_new(
    plan: Vec<(usize, Vec<Value<'static>>, Vec<Value<'static>>)>,
) -> Vec<(Vec<Value<'static>>, Vec<Value<'static>>)> {
    plan.into_iter().map(|(_, old, new)| (old, new)).collect()
}

/// How the rows are written, read before the table is borrowed.
pub(super) struct How {
    pub(super) returning: bool,
    pub(super) after: bool,
    pub(super) inplace: bool,
    pub(super) version: u64,
    pub(super) prune_horizon: u64,
    /// the functions an expression index may call
    pub(super) key_functions: Option<spg_storage::Catalog>,
}

impl Engine {
    /// Tuple locks on the rows at `positions` before anything mutates them
    /// (PG's READ COMMITTED serialises same-row writers here; a conflict
    /// surfaces as LockWouldBlock and the host runs the statement again),
    /// and, in place, no other writer's stamp on them.
    pub(super) fn lock_targets(
        &mut self,
        target: (&str, bool, crate::epq::HostPick),
        positions: impl IntoIterator<Item = usize> + Clone,
        mode: crate::locks::LockMode,
        version: u64,
    ) -> Result<(), EngineError> {
        self.lock_targets_of(target, positions.clone(), positions, mode, version)
    }

    /// [`Self::lock_targets`] for some of the rows the statement matched,
    /// `matched`: the run after a wait takes up all of them again, not
    /// only the ones being locked when it had to wait.
    pub(super) fn lock_targets_of(
        &mut self,
        (name, qualified, pick): (&str, bool, crate::epq::HostPick),
        positions: impl IntoIterator<Item = usize> + Clone,
        matched: impl IntoIterator<Item = usize>,
        mode: crate::locks::LockMode,
        version: u64,
    ) -> Result<(), EngineError> {
        let dml_in_tx = self
            .current_tx
            .is_some_and(|tx| self.tx_catalogs.contains_key(&tx));
        let any = positions.clone().into_iter().next().is_some();
        // an autocommit writer with an empty lock table has nobody to conflict with
        if (dml_in_tx || self.shared.locks.lock().locked_row_count() > 0) && any {
            let t = (self.active_catalog().get_written(name, qualified))
                .ok_or_else(|| missing(name))?;
            let rel = t.rel_id();
            let rids: Vec<RowId> = (positions.clone().into_iter())
                .filter_map(|pos| t.rowids().get(pos).copied())
                .collect();
            let who = self.lock_identity(version);
            if let Err(e) = self.lock_dml_rows(rel, &rids, mode, who) {
                // a failed autocommit statement is a failed implicit
                // transaction, unless it waits and keeps what it holds
                if !dml_in_tx && !matches!(e, EngineError::LockWouldBlock) {
                    self.shared.locks.lock().release_all(who);
                }
                self.note_epq_rows(pick, name, qualified, matched, &e);
                return Err(e);
            }
        }
        if self.mvcc_inplace()
            && let Err(e) = self.targets_unstamped(name, qualified, positions, version)
        {
            self.note_epq_rows(pick, name, qualified, matched, &e);
            return Err(e);
        }
        Ok(())
    }

    /// Write `planned` (position, new values) over the rows at those positions.
    pub(super) fn write_update_rows(
        &mut self,
        (name, qualified): (&str, bool),
        planned: &[(usize, Vec<Value<'static>>)],
        how: &How,
        w: &mut Written,
    ) -> Result<(), EngineError> {
        let table = (self.active_catalog_mut().get_written_mut(name, qualified))
            .ok_or_else(|| missing(name))?;
        table.set_prune_horizon(how.prune_horizon);
        let expr_plan = crate::expr_index::ExprKeyPlan::for_table(table)?;
        let key_columns = expr_plan.as_ref().map(|_| table.schema_shared());
        let indexed = crate::expr_index::indexed_columns(table);
        let v = how.version;
        for (pos, new_vals) in planned {
            let pos = *pos;
            let old_row = table.rows()[pos].clone();
            w.written += 1;
            w.changed += usize::from(*new_vals != old_row.values);
            if how.returning {
                w.news.push(new_vals.clone());
                w.olds.push(old_row.values.clone());
            }
            let was = how
                .returning
                .then(|| (returning::Version::at(table, pos), v));
            if how.inplace {
                // tombstone the old version and append the new; appending
                // shifts no earlier position, so later positions stay valid
                not_updated_concurrently(table, pos, v)?;
                let hot = crate::expr_index::heap_only(&indexed, &old_row.values, new_vals);
                let _ = table.mark_row_updated(pos, v, hot);
                let keys = match (&expr_plan, &key_columns) {
                    (Some(plan), Some(cols)) => {
                        Some(plan.row_keys(&cols.columns, new_vals, how.key_functions.as_ref())?)
                    }
                    _ => None,
                };
                table
                    .insert_with_xmin_keyed(Row::new(new_vals.clone()), v, keys.as_deref())
                    .map_err(EngineError::Storage)?;
                w.rid_pairs.extend(table.link_update(pos));
            } else {
                table.update_row(pos, new_vals.clone())?;
            }
            if how.returning {
                let at = if how.inplace {
                    table.rows().len() - 1
                } else {
                    pos
                };
                w.versions.push(returning::Version::at(table, at));
                w.old_versions.push(was);
            }
            if how.after {
                w.after_rows.push((Row::new(new_vals.clone()), old_row));
            }
        }
        Ok(())
    }

    /// Once every row is written: the keys' actions, the AFTER row
    /// triggers, the counters, and the statement's answer.
    pub(super) fn finish_update(
        &mut self,
        stmt: &spg_sql::ast::UpdateStatement,
        (cols, after, cfg): (
            &[ColumnSchema],
            &super::fk_row_triggers::TriggerList,
            Option<&str>,
        ),
        mut w: Written,
        sources: Option<source_rows::SourceRows>,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let key = self.target_key(&stmt.table, stmt.table_qualified);
        self.record_update_pairs(&key, core::mem::take(&mut w.rid_pairs));
        self.note_updated(&stmt.table, core::mem::take(&mut w.transition));
        let early = self.update_early(stmt, &mut w, sources)?;
        self.fire_fk_before(&stmt.table, &[], cancel)?;
        // AFTER row triggers run once the statement and the keys' actions are done, live
        let (mut deferred, mut notices) = (Vec::new(), Vec::new());
        for (new_row, old_row) in w.after_rows {
            self.fire_row_trigger_list_in(
                None,
                (&stmt.table, cols, after),
                ("UPDATE", Timing::AfterLive),
                (Some(new_row), Some(&old_row)),
                cfg,
                (&mut deferred, &mut notices),
            )?;
        }
        self.queue_raised(notices);
        self.execute_deferred_trigger_stmts(deferred, cancel)?;
        // MySQL reports the rows changed (`UPDATE t SET v = v` changes none),
        // PostgreSQL every row matched
        let (affected, changed) = if self.sess().speaks_mysql {
            (self.mysql_note_update(w.matched, w.changed), w.changed)
        } else {
            (w.written, w.written)
        };
        // this connection's transaction state, not the engine-wide one: an
        // autocommit write must count toward auto-analyze
        if self.catalog_change_is_committed() && changed > 0 {
            self.count_modified_rows(&stmt.table, changed as u64);
        }
        self.count_writes(&stmt.table, 0, w.written, 0);
        if changed > 0 {
            self.maybe_autovacuum(&stmt.table);
        }
        if let Some(r) = early.done(self) {
            return Ok(r);
        }
        Ok(QueryResult::CommandOk {
            affected,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }
}

pub(super) fn missing(name: &str) -> EngineError {
    EngineError::Storage(StorageError::TableNotFound { name: name.into() })
}
