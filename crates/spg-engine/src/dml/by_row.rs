//! UPDATE and DELETE one row at a time when the target has BEFORE row
//! triggers, as PostgreSQL 18.6 runs them: a row's triggers fire, the
//! statements they run take effect at once, and the row is checked and
//! written before the next row's triggers fire. A later row's trigger thus
//! reads, updates or deletes a row the statement already wrote, and a row
//! an earlier row's trigger changed fails the statement (27000) when the
//! statement reaches it.
//!
//! MySQL, whose triggers may not write the table that fired them, and the
//! path without in-place versions keep the batch.

use alloc::vec::Vec;

use spg_storage::{ColumnSchema, Row, Value};

use super::fk_row_triggers::TriggerList;
use super::update_rows::{How, Written, missing};
use crate::locks::LockMode;
use crate::row_trigger_list::Timing;
use crate::trigger_reads::TriggerReader;
use crate::{CancelToken, Engine, EngineError};

/// The table an UPDATE or DELETE writes row by row.
pub(super) struct Target<'a> {
    pub(super) name: &'a str,
    pub(super) qualified: bool,
    pub(super) cols: &'a [ColumnSchema],
    pub(super) cfg: Option<&'a str>,
}

impl Engine {
    /// Whether a statement whose target has `before` row triggers writes row by row.
    pub(super) fn writes_by_row<T>(&self, before: &[T]) -> bool {
        !before.is_empty() && self.mvcc_inplace() && !self.sess().speaks_mysql
    }

    /// An UPDATE's `planned` rows (position, new values), row by row.
    pub(super) fn update_by_row(
        &mut self,
        t: &Target<'_>,
        (set, sess, view_check): (
            &[alloc::string::String],
            &crate::eval::DmlSession,
            Option<&super::ViewCheck>,
        ),
        planned: Vec<(usize, Vec<Value<'static>>)>,
        how: &How,
        w: &mut Written,
    ) -> Result<(), EngineError> {
        let list = self.update_triggers(t.name, "BEFORE", set);
        let own = how.version;
        let matched: Vec<usize> = planned.iter().map(|(p, _)| *p).collect();
        let with = self.changed_by_with(t, matched.iter().copied(), own)?;
        for (pos, new) in planned {
            let mine = !with.contains(&pos);
            let old = self.untouched_row(t, pos, own, mine.then_some("updated"))?;
            let fired = self.before_row_now(t, &list, "UPDATE", (Some(Row::new(new)), &old))?;
            let Some(row) = fired else {
                continue;
            };
            if mine {
                self.untouched_row(t, pos, own, Some("updated"))?;
            }
            let mut one = alloc::vec![(pos, row.values)];
            self.check_update_plan(
                (t.name, t.qualified),
                t.cols,
                &mut one,
                sess,
                view_check,
                None,
                &mut Default::default(),
            )?;
            let at = one.iter().map(|(p, _)| *p);
            let all = matched.iter().copied();
            self.lock_targets_of((t.name, t.qualified), at, all, LockMode::NoKeyUpdate, own)?;
            self.write_update_rows((t.name, t.qualified), &one, how, w)?;
        }
        Ok(())
    }

    /// A DELETE's rows at `positions` (their values in `olds`), row by row:
    /// each tombstoned once its triggers and their statements are done. The
    /// rows a trigger kept are left out of both; the rows tombstoned, counted.
    pub(super) fn delete_by_row(
        &mut self,
        t: &Target<'_>,
        before: &[(
            spg_storage::FunctionDef,
            alloc::string::String,
            alloc::string::String,
        )],
        positions: &mut Vec<usize>,
        olds: &mut Vec<Vec<Value<'static>>>,
    ) -> Result<usize, EngineError> {
        let list: TriggerList = (before.iter())
            .map(|(fd, when, name)| (fd.clone(), Vec::new(), when.clone(), name.clone()))
            .collect();
        let own = self.writer_version_for_current_stmt();
        let matched = positions.clone();
        let with = self.changed_by_with(t, matched.iter().copied(), own)?;
        let (mut kept, mut kept_olds, mut deleted) = (Vec::new(), Vec::new(), 0);
        for (pos, old_vals) in positions.drain(..).zip(olds.drain(..)) {
            let mine = !with.contains(&pos);
            let old = self.untouched_row(t, pos, own, mine.then_some("updated"))?;
            if self
                .before_row_now(t, &list, "DELETE", (None, &old))?
                .is_none()
            {
                continue;
            }
            if mine {
                self.untouched_row(t, pos, own, Some("deleted"))?;
            }
            let all = matched.iter().copied();
            self.lock_targets_of((t.name, t.qualified), [pos], all, LockMode::Exclusive, own)?;
            let table = (self
                .active_catalog_mut()
                .get_written_mut(t.name, t.qualified))
            .ok_or_else(|| missing(t.name))?;
            super::not_updated_concurrently(table, pos, own)?;
            deleted += table.mark_rows_deleted(&[pos], own);
            kept.push(pos);
            kept_olds.push(old_vals);
        }
        (*positions, *olds) = (kept, kept_olds);
        Ok(deleted)
    }

    /// The rows at `positions` the statement's own WITH query already
    /// changed: no trigger did, and they are left as they are.
    fn changed_by_with(
        &self,
        t: &Target<'_>,
        positions: impl Iterator<Item = usize>,
        own: u64,
    ) -> Result<Vec<usize>, EngineError> {
        let table = (self.active_catalog().get_written(t.name, t.qualified))
            .ok_or_else(|| missing(t.name))?;
        Ok(positions
            .filter(|p| crate::read_view::changed_here(table, *p, Some(own)))
            .collect())
    }

    /// The row at `pos`, refused in the words of `what` when a statement a
    /// trigger ran has updated or deleted it.
    fn untouched_row(
        &self,
        t: &Target<'_>,
        pos: usize,
        own: u64,
        what: Option<&str>,
    ) -> Result<Row<'static>, EngineError> {
        let table = (self.active_catalog().get_written(t.name, t.qualified))
            .ok_or_else(|| missing(t.name))?;
        if let Some(what) = what {
            crate::read_view::untouched(table, pos, own, what)?;
        }
        Ok(table.rows()[pos].clone())
    }

    /// A row's BEFORE triggers and, at once, the statements they ran; the
    /// row as they return it, `None` when one returned NULL. Their queries
    /// see the target as the statement has left it.
    fn before_row_now(
        &mut self,
        t: &Target<'_>,
        list: &TriggerList,
        op: &str,
        (new, old): (Option<Row<'static>>, &Row<'static>),
    ) -> Result<Option<Row<'static>>, EngineError> {
        let reader =
            (self.reader_for(t.name, list.iter().map(|(fd, ..)| fd))).map(TriggerReader::caught_up);
        let (mut deferred, mut notices) = (Vec::new(), Vec::new());
        let fired = self.fire_row_trigger_list_in(
            reader.as_ref(),
            (t.name, t.cols, list),
            (op, Timing::Before),
            (new, Some(old)),
            t.cfg,
            (&mut deferred, &mut notices),
        )?;
        // the reader's copy shares the table, which the statements would copy
        drop(reader);
        self.queue_raised(notices);
        self.execute_deferred_trigger_stmts(deferred, CancelToken::none())?;
        Ok(fired)
    }
}
