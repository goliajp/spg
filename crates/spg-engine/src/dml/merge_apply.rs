//! MERGE's actions written to the target in the order the source rows took
//! them, as PostgreSQL 18.6 writes them: each row's BEFORE triggers, checks
//! and write happen before the next row's, so a trigger reading the target
//! sees the rows written before it, a key an earlier UPDATE frees is free for
//! a later INSERT, and an INSERT before an UPDATE meets the key still taken.
//!
//! Without BEFORE row triggers on the target, a run of actions of one kind
//! is written as one batch, as the UPDATE and DELETE executors write theirs.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Overriding};
use spg_storage::{ColumnSchema, Row, StorageError, Value};

use super::merge_returning::MergeRetRecord;
use super::merge_stats::MergeStats;
use super::{InsertScope, child_rows, merge_hierarchy, returning};
use crate::constraints::ParentKeyView;
use crate::merge_after::MergeFired;
use crate::{CancelToken, Engine, EngineError, QueryResult};

mod once;
pub(super) use once::first_touch;

/// One action a source row (or, for BY SOURCE, a target row) took.
pub(super) enum MergeAct {
    Update {
        pos: usize,
        new: Vec<Value<'static>>,
        ret: Option<usize>,
    },
    Delete {
        pos: usize,
        ret: Option<usize>,
    },
    /// The columns it wrote and the row so far: it runs as an INSERT, so
    /// the columns it leaves out take their defaults.
    Insert {
        written: Vec<usize>,
        vals: Vec<Value<'static>>,
        ret: Option<usize>,
        overriding: Overriding,
    },
}

impl MergeAct {
    fn kind(&self) -> u8 {
        match self {
            MergeAct::Update { .. } => 0,
            MergeAct::Delete { .. } => 1,
            MergeAct::Insert { .. } => 2,
        }
    }

    fn pos_mut(&mut self) -> Option<&mut usize> {
        match self {
            MergeAct::Update { pos, .. } | MergeAct::Delete { pos, .. } => Some(pos),
            MergeAct::Insert { .. } => None,
        }
    }
}

pub(super) struct MergeTarget<'a> {
    pub(super) name: &'a str,
    pub(super) cols: &'a [ColumnSchema],
    pub(super) sess: &'a crate::eval::DmlSession,
}

type Triggers = super::fk_row_triggers::TriggerList;

/// What the actions applied so far left, for the next ones and the end.
struct Applied {
    stats: MergeStats,
    fired: Vec<MergeFired>,
    /// the deleted rows' values, for the keys referencing them
    gone: Vec<Vec<Value<'static>>>,
    cfg: Option<String>,
    set: Vec<String>,
    before_update: Triggers,
    before_delete: Triggers,
    after_update: bool,
    after_delete: bool,
    after_insert: bool,
    insert_scope: InsertScope,
    collect_inserted_keys: bool,
    inserted: Vec<returning::Version>,
    /// The UPDATE actions' rows (position, old, new), whose foreign keys
    /// and deferrable keys are checked once every action is written, as
    /// PostgreSQL 18.6 checks them at the end of the statement; `None`
    /// without in-place versions, where each run checks its own.
    at_end: Option<Vec<(usize, Vec<Value<'static>>, Vec<Value<'static>>)>>,
}

impl Engine {
    /// Write `acts` in their order; the rows written, as MERGE's tag counts them.
    pub(super) fn apply_merge_acts(
        &mut self,
        stmt: &spg_sql::ast::MergeStatement,
        t: &MergeTarget<'_>,
        mut acts: Vec<MergeAct>,
        ret: &mut [MergeRetRecord],
        cancel: CancelToken<'_>,
    ) -> Result<MergeStats, EngineError> {
        let xmin = self.writer_version_for_current_stmt();
        // checked before the first write, so a statement run again has written nothing
        if self.mvcc_inplace()
            && let Some(table) = self.active_catalog().get(t.name)
        {
            let positions: Vec<usize> = acts
                .iter_mut()
                .filter_map(|a| a.pos_mut().copied())
                .collect();
            super::targets_not_updated_concurrently(table, positions, xmin, self.stamped_answer())?;
        }
        // every UPDATE action's columns count for every updated row
        let set: Vec<String> = (stmt.clauses.iter())
            .filter_map(|c| match &c.action {
                spg_sql::ast::MergeAction::Update { assignments } => Some(assignments),
                _ => None,
            })
            .flat_map(|a| a.iter().map(|(col, _)| col.clone()))
            .collect();
        let row_list = |e: &Self, event: &str, timing: &str| -> Triggers {
            (e.snapshot_row_triggers(t.name, event, timing).into_iter())
                .map(|(fd, when, name)| (fd, Vec::new(), when, name))
                .collect()
        };
        let inplace = self.mvcc_inplace();
        let insert_scope = if inplace {
            InsertScope::MergeAtEnd
        } else {
            InsertScope::Merge
        };
        let mut st = Applied {
            stats: MergeStats::default(),
            fired: Vec::new(),
            gone: Vec::new(),
            cfg: (self.sess().session_params)
                .get("default_text_search_config")
                .cloned(),
            before_update: self.update_triggers(t.name, "BEFORE", &set),
            before_delete: row_list(self, "DELETE", "BEFORE"),
            after_update: !self.update_triggers(t.name, "AFTER", &set).is_empty(),
            after_delete: !row_list(self, "DELETE", "AFTER").is_empty(),
            after_insert: !row_list(self, "INSERT", "AFTER").is_empty(),
            insert_scope,
            collect_inserted_keys: inplace
                && (self.active_catalog().get(t.name))
                    .is_some_and(|table| !table.schema().foreign_keys.is_empty()),
            inserted: Vec::new(),
            at_end: inplace.then(Vec::new),
            set,
        };
        let by_row = !st.before_update.is_empty()
            || !st.before_delete.is_empty()
            || !row_list(self, "INSERT", "BEFORE").is_empty();
        let mut rest = acts.as_mut_slice();
        while !rest.is_empty() {
            let run = if by_row {
                1
            } else {
                let kind = rest[0].kind();
                rest.iter().take_while(|a| a.kind() == kind).count()
            };
            let (seg, later) = core::mem::take(&mut rest).split_at_mut(run);
            match seg[0].kind() {
                0 => self.merge_updates(t, seg, later, ret, &mut st, (xmin, cancel))?,
                1 => self.merge_deletes(t, seg, later, ret, &mut st, (xmin, cancel))?,
                _ => self.merge_inserts(t, seg, ret, &mut st)?,
            }
            rest = later;
        }
        if let Some(plan) = st
            .at_end
            .take()
            .filter(|p| !p.is_empty() || st.stats.inserted > 0)
        {
            let target = super::by_row::Target {
                name: t.name,
                qualified: false,
                cols: t.cols,
                cfg: st.cfg.as_deref(),
            };
            self.update_ends(&target, &plan, xmin)?;
        }
        // the referencing keys take their actions once every action is
        // written, as PostgreSQL's run at the end of the statement: a row a
        // later source row unlinks from a deleted parent stays
        let gone = core::mem::take(&mut st.gone);
        self.cascade_fk_deletes(
            t.name,
            &gone,
            ParentKeyView::Written,
            &mut Default::default(),
        )?;
        self.merge_inserted_keys(t.name, &st.inserted)?;
        let deleted: &[&str] = if gone.is_empty() { &[] } else { &["DELETE"] };
        self.fire_fk_before(t.name, deleted, cancel)?;
        self.merge_after_rows(
            (t.name, t.cols),
            st.cfg.as_deref(),
            &st.fired,
            &st.set,
            cancel,
        )?;
        Ok(st.stats)
    }

    fn merge_updates(
        &mut self,
        t: &MergeTarget<'_>,
        seg: &mut [MergeAct],
        later: &mut [MergeAct],
        ret: &mut [MergeRetRecord],
        st: &mut Applied,
        (xmin, cancel): (u64, CancelToken<'_>),
    ) -> Result<(), EngineError> {
        let mut updates: Vec<(usize, Vec<Value<'static>>)> = Vec::new();
        let mut slots: Vec<Option<usize>> = Vec::new();
        let mut olds: Vec<Row<'static>> = Vec::new();
        let (mut deferred, mut notices) = (Vec::new(), Vec::new());
        for act in seg.iter() {
            let MergeAct::Update {
                pos,
                new,
                ret: slot,
            } = act
            else {
                continue;
            };
            let fires = !st.before_update.is_empty();
            let old = self.merge_target_row(t.name, *pos, (xmin, fires))?;
            let row = self.merge_before(
                t,
                (&st.before_update, "UPDATE"),
                (Some(Row::new(new.clone())), &old),
                st.cfg.as_deref(),
                (&mut deferred, &mut notices),
            )?;
            if let Some(row) = row {
                updates.push((*pos, row.values));
                slots.push(*slot);
                olds.push(old);
            }
        }
        if !updates.is_empty() {
            // every check an UPDATE makes, on what the BEFORE triggers left
            let mut moved = child_rows::Moved::default();
            let checked = self.check_update_plan(
                (t.name, false),
                t.cols,
                &mut updates,
                t.sess,
                None,
                None,
                st.at_end.is_none().then_some(&mut moved),
            )?;
            if let Some(plan) = st.at_end.as_mut() {
                plan.extend(checked);
            } else {
                // a row a later action takes may be one their cascade wrote again
                let unread = ret.iter_mut().filter(|r| r.old_version.is_none());
                let positions = later.iter_mut().filter_map(MergeAct::pos_mut);
                moved.follow(
                    self,
                    t.name,
                    positions.chain(unread.filter_map(|r| r.old_pos.as_mut())),
                );
            }
        }
        self.note_merge_rows(t.name, &updates, &[]);
        self.count_writes(t.name, 0, updates.len(), 0);
        let inplace = self.mvcc_inplace();
        let key_functions = crate::expr_index::function_scope(self.active_catalog(), t.name);
        let prune_horizon = self.version_prune_horizon();
        let table = self.merge_table_mut(t.name)?;
        table.set_prune_horizon(prune_horizon);
        let expr_plan = crate::expr_index::ExprKeyPlan::for_table(table)?;
        let key_columns = expr_plan.as_ref().map(|_| table.schema_shared());
        let indexed = crate::expr_index::indexed_columns(table);
        for ((idx, new_vals), slot) in updates.iter().zip(&slots) {
            if let Some(r) = slot.map(|s| &mut ret[s]) {
                r.old_version = r.old_pos.map(|p| (returning::Version::at(table, p), xmin));
            }
            if inplace {
                // MVCC: tombstone the old version and append the new; appending
                // keeps the remaining positions valid
                super::not_updated_concurrently(table, *idx, xmin)?;
                let old = table.row_values_at(*idx).unwrap_or_default();
                let hot = crate::expr_index::heap_only(&indexed, old, new_vals);
                let _ = table.mark_row_updated(*idx, xmin, hot);
                let keys = match (&expr_plan, &key_columns) {
                    (Some(plan), Some(cols)) => {
                        Some(plan.row_keys(&cols.columns, new_vals, key_functions.as_ref())?)
                    }
                    _ => None,
                };
                table
                    .insert_with_xmin_keyed(Row::new(new_vals.clone()), xmin, keys.as_deref())
                    .map_err(EngineError::Storage)?;
                table.link_update(*idx);
            } else {
                table
                    .update_row(*idx, new_vals.clone())
                    .map_err(EngineError::Storage)?;
            }
            let at = if inplace {
                table.rows().len() - 1
            } else {
                *idx
            };
            if let Some(s) = slot {
                ret[*s].new_version = Some(returning::Version::at(table, at));
            }
        }
        st.stats.updated += updates.len();
        if st.after_update {
            let done = updates.into_iter().zip(olds);
            st.fired
                .extend(done.map(|((_, new), old)| MergeFired::Update(new, old)));
        }
        self.queue_raised(notices);
        self.execute_deferred_trigger_stmts(deferred, cancel)
    }

    fn merge_deletes(
        &mut self,
        t: &MergeTarget<'_>,
        seg: &mut [MergeAct],
        later: &mut [MergeAct],
        ret: &mut [MergeRetRecord],
        st: &mut Applied,
        (xmin, cancel): (u64, CancelToken<'_>),
    ) -> Result<(), EngineError> {
        let mut kept: Vec<(usize, Row<'static>, Option<usize>)> = Vec::new();
        let (mut deferred, mut notices) = (Vec::new(), Vec::new());
        for act in seg.iter() {
            let MergeAct::Delete { pos, ret: slot } = act else {
                continue;
            };
            let fires = !st.before_delete.is_empty();
            let old = self.merge_target_row(t.name, *pos, (xmin, fires))?;
            let fired = self.merge_before(
                t,
                (&st.before_delete, "DELETE"),
                (None, &old),
                st.cfg.as_deref(),
                (&mut deferred, &mut notices),
            )?;
            if fired.is_some() || st.before_delete.is_empty() {
                kept.push((*pos, old, *slot));
            }
        }
        let positions: Vec<usize> = kept.iter().map(|(p, ..)| *p).collect();
        self.note_merge_rows(t.name, &[], &positions);
        self.count_writes(t.name, 0, 0, positions.len());
        let inplace = self.mvcc_inplace();
        let prune_horizon = self.version_prune_horizon();
        let table = self.merge_table_mut(t.name)?;
        table.set_prune_horizon(prune_horizon);
        for (pos, _, slot) in &kept {
            if let Some(s) = slot {
                ret[*s].old_version = Some((returning::Version::at(table, *pos), xmin));
            }
        }
        if inplace {
            // tombstoned, as a DELETE's rows are: removed outright, they would
            // leave the snapshot of every reader sharing the committed tables
            for &idx in &positions {
                super::not_updated_concurrently(table, idx, xmin)?;
                let _ = table.mark_row_deleted(idx, xmin);
            }
        } else if !positions.is_empty() {
            table.delete_rows(&positions);
            // the rows after a removed one moved up
            let gone: BTreeSet<usize> = positions.iter().copied().collect();
            let shift = |p: &mut usize| *p -= gone.range(..*p).count();
            later
                .iter_mut()
                .filter_map(MergeAct::pos_mut)
                .for_each(shift);
            let unread = ret.iter_mut().filter(|r| r.old_version.is_none());
            unread.filter_map(|r| r.old_pos.as_mut()).for_each(shift);
        }
        st.stats.deleted += kept.len();
        st.gone
            .extend(kept.iter().map(|(_, r, _)| r.values.clone()));
        if st.after_delete {
            st.fired
                .extend(kept.into_iter().map(|(_, old, _)| MergeFired::Delete(old)));
        }
        self.queue_raised(notices);
        self.execute_deferred_trigger_stmts(deferred, cancel)
    }

    /// The INSERT actions, through the INSERT executor: their omitted columns
    /// take defaults (a `serial`'s next id, a STORED generated column), and
    /// the end-of-statement checks and AFTER triggers belong to the MERGE.
    fn merge_inserts(
        &mut self,
        t: &MergeTarget<'_>,
        seg: &mut [MergeAct],
        ret: &mut [MergeRetRecord],
        st: &mut Applied,
    ) -> Result<(), EngineError> {
        for act in seg.iter_mut() {
            let MergeAct::Insert {
                written,
                vals,
                ret: slot,
                overriding,
            } = act
            else {
                continue;
            };
            let columns: Vec<String> = (written.iter())
                .filter_map(|&p| t.cols.get(p).map(|c| c.name.clone()))
                .collect();
            let typed = |p: usize| merge_hierarchy::literal(vals[p].clone(), t.cols.get(p));
            let row: Vec<Expr> = written
                .iter()
                .map(|&p| typed(p))
                .collect::<Result<_, _>>()?;
            let insert = spg_sql::ast::InsertStatement {
                ctes: Vec::new(),
                table: String::from(t.name),
                table_qualified: false,
                alias: None,
                columns: (!columns.is_empty()).then_some(columns),
                rows: alloc::vec![row],
                select_source: None,
                on_conflict: None,
                // Its RETURNING is the row as stored, for MERGE's own
                // RETURNING and AFTER triggers, and where it was written.
                returning: (slot.is_some() || st.after_insert || st.collect_inserted_keys)
                    .then(super::merge_returning::stored_and_where),
                overriding: *overriding,
                mysql_ignore: false,
            };
            let done = self.exec_insert_inner(insert, st.insert_scope);
            // a BEFORE INSERT trigger may have dropped the row
            let wrote = match done? {
                QueryResult::CommandOk { affected: n, .. } => n > 0,
                QueryResult::Rows { rows, .. } => match rows.first().map(|r| r.values.as_slice()) {
                    Some([stored @ .., Value::Tid(_, off), Value::Xid(xmin), oid]) => {
                        let version = returning::Version::from_cells(*off, *xmin);
                        if st.collect_inserted_keys {
                            st.inserted.push(version);
                        }
                        if st.after_insert {
                            st.fired.push(MergeFired::Insert(stored.to_vec()));
                        }
                        // MERGE … RETURNING shows the row as stored
                        if let Some(r) = slot.map(|s| &mut ret[s]) {
                            r.target_final = stored.to_vec();
                            r.new = Some(stored.to_vec());
                            r.new_version = Some(version);
                            // the partition it was routed to
                            r.table_oid = match oid {
                                Value::BigInt(o) => Some(*o),
                                Value::Int(o) => Some(i64::from(*o)),
                                _ => None,
                            };
                        }
                        true
                    }
                    _ => false,
                },
            };
            st.stats.inserted += usize::from(wrote);
        }
        Ok(())
    }

    fn merge_inserted_keys(
        &mut self,
        name: &str,
        inserted: &[returning::Version],
    ) -> Result<(), EngineError> {
        if inserted.is_empty() {
            return Ok(());
        }
        let table = self
            .active_catalog()
            .get(name)
            .ok_or_else(|| missing(name))?;
        let live = self.check_snapshot();
        let values: Vec<_> = inserted
            .iter()
            .filter_map(|version| version.live_row(table, &live))
            .map(|row| row.values.clone())
            .collect();
        self.inserted_keys_hold(name, table.schema().foreign_keys.clone(), &values)
    }

    /// A row's BEFORE triggers. They exist only when every action is
    /// written before the next one's triggers fire, so their queries see
    /// the target as the statement has left it.
    fn merge_before(
        &mut self,
        t: &MergeTarget<'_>,
        (list, op): (&Triggers, &str),
        (new, old): (Option<Row<'static>>, &Row<'static>),
        cfg: Option<&str>,
        queued: (
            &mut Vec<crate::triggers::DeferredEmbeddedStmt>,
            &mut Vec<(crate::NoticeSeverity, String)>,
        ),
    ) -> Result<Option<Row<'static>>, EngineError> {
        let reader = (self.reader_for(t.name, list.iter().map(|(fd, ..)| fd)))
            .map(crate::trigger_reads::TriggerReader::caught_up);
        self.fire_row_trigger_list_in(
            reader.as_ref(),
            (t.name, t.cols, list),
            (op, crate::row_trigger_list::Timing::Before),
            (new, Some(old)),
            cfg,
            queued,
        )
    }

    /// The row an action is about to take, as long as no trigger has
    /// updated or deleted it since the statement found it.
    fn merge_target_row(
        &self,
        name: &str,
        pos: usize,
        (own, fires): (u64, bool),
    ) -> Result<Row<'static>, EngineError> {
        let t = self
            .active_catalog()
            .get(name)
            .ok_or_else(|| missing(name))?;
        crate::read_view::unmodified_by_triggers(t, pos, own, fires)?;
        Ok(t.rows()[pos].clone())
    }

    fn merge_table_mut(&mut self, name: &str) -> Result<&mut spg_storage::Table, EngineError> {
        (self.active_catalog_mut().get_mut(name)).ok_or_else(|| missing(name))
    }
}

fn missing(name: &str) -> EngineError {
    EngineError::Storage(StorageError::TableNotFound { name: name.into() })
}
