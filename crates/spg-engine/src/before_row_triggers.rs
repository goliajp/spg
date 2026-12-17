//! BEFORE row triggers in PostgreSQL 18.6's order: ahead of every check,
//! so the row a trigger returns is the one held to NOT NULL, CHECK and the
//! keys, matched against ON CONFLICT and written. The row ON CONFLICT DO
//! UPDATE changes is an UPDATE's, with its BEFORE and AFTER UPDATE triggers.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, Row, Value};

use crate::dml::apply_generated_stored_columns;
use crate::dml::auto_renumber::AutoRenumber;
use crate::dml::implicit_null::HeldNulls;
use crate::row_trigger_list::Timing;
use crate::trigger_reads::TriggerReader;
use crate::{CancelToken, Engine, EngineError, triggers};

/// An ON CONFLICT DO UPDATE's row: its position, the new values, the old.
pub(crate) type Upsert = (usize, Vec<Value<'static>>, Vec<Value<'static>>);

impl Engine {
    /// Whether the BEFORE triggers let this row proceed to deletion.
    pub(crate) fn before_delete_keeps_row(
        &self,
        (table, columns, list): (
            &str,
            &[ColumnSchema],
            &[(spg_storage::FunctionDef, String, String)],
        ),
        (reader, types, session_cfg): (Option<&TriggerReader>, &[(String, String)], Option<&str>),
        old: &Row<'static>,
        (deferred, notices): (
            &mut Vec<triggers::DeferredEmbeddedStmt>,
            &mut Vec<(crate::NoticeSeverity, String)>,
        ),
    ) -> Result<bool, EngineError> {
        for (fd, when, name) in list {
            if !self.when_holds(when, None, Some(old), columns)? {
                continue;
            }
            if fd.language == crate::mysql_triggers::LANGUAGE {
                self.fire_mysql_trigger((reader, table), fd, (None, Some(old)), columns)?;
                continue;
            }
            let raise_sink = triggers::NoticeSink::default();
            let fired = triggers::fire_row_trigger_reading(
                fd,
                (None, Some(old)),
                table,
                columns,
                &[],
                session_cfg,
                false,
                &triggers::TgMeta::row("DELETE", name, self.firing_depth()),
                Some(&raise_sink),
                (reader, types),
            );
            notices.extend(raise_sink.into_inner());
            let (outcome, ran) = fired.map_err(triggers::trigger_error_to_engine)?;
            deferred.extend(ran);
            if matches!(outcome, triggers::TriggerOutcome::Skip) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The proposed rows through `table`'s BEFORE INSERT row triggers: as
    /// they return them, a row returned as NULL left out. Without `follow`
    /// (ON CONFLICT, which decides a row's fate after all of them ran) the
    /// queries see the table only for the first row. The rows take their
    /// AUTO_INCREMENT values from `renumber` once their triggers have run.
    pub(crate) fn before_insert_rows(
        &mut self,
        (table, key): (&str, &str),
        triggers: &[(spg_storage::FunctionDef, String, String)],
        columns: &[ColumnSchema],
        session_cfg: Option<&str>,
        rows: Vec<Vec<Value<'static>>>,
        (mysql, follow): (bool, bool),
        mut renumber: Option<&mut AutoRenumber>,
    ) -> Result<Vec<Vec<Value<'static>>>, EngineError> {
        // a one-row statement's row is in once it is written
        let many = rows.len() > 1;
        if triggers.is_empty() {
            let first = rows.first().filter(|_| many);
            self.mysql_first_row_checked((table, key), columns, first, false)?;
            return Ok(rows);
        }
        let list: Vec<_> = (triggers.iter())
            .map(|(fd, when, name)| (fd.clone(), Vec::new(), when.clone(), name.clone()))
            .collect();
        let (mut deferred, mut notices) = (Vec::new(), Vec::new());
        let mut out: Vec<Vec<Value<'static>>> = Vec::with_capacity(rows.len());
        // the statement has written nothing yet; each row it keeps is told to the reader
        let mut reader = self
            .reader_for(table, list.iter().map(|(fd, ..)| fd))
            .map(TriggerReader::caught_up);
        for (i, mut values) in rows.into_iter().enumerate() {
            let zeros = (renumber.as_ref()).map_or_else(Vec::new, |r| r.hide(i, &mut values));
            let mut fired = self.fire_row_trigger_list_in(
                reader.as_ref(),
                (table, columns, &list),
                ("INSERT", Timing::Before),
                (Some(Row::new(values)), None),
                session_cfg,
                (&mut deferred, &mut notices),
            )?;
            if let (Some(row), Some(r)) = (&mut fired, renumber.as_deref_mut()) {
                r.fired((i, out.len()), zeros, &mut row.values, follow);
            }
            match (&fired, reader.as_mut()) {
                (Some(r), Some(reader)) if follow => reader.saw_insert(r.values.clone()),
                (_, Some(reader)) => reader.fall_behind(),
                _ => {}
            }
            out.extend(fired.map(|r| r.values));
            if i == 0 && mysql && many {
                // what the first row's triggers queued runs before the second row's triggers
                let queued = core::mem::take(&mut deferred);
                self.execute_deferred_trigger_stmts(queued, CancelToken::none())?;
                self.mysql_first_row_checked((table, key), columns, out.first(), true)?;
            }
        }
        if follow && renumber.is_some_and(|r| r.wrote_no_generated_id()) {
            self.release_unused_mysql_auto();
        }
        // stored generated columns follow what the triggers made of the row
        apply_generated_stored_columns(self, columns, &mut out, mysql)?;
        self.queue_raised(notices);
        self.execute_deferred_trigger_stmts(deferred, CancelToken::none())?;
        Ok(out)
    }

    /// An UPDATE's planned rows (position, new values) through `table`'s
    /// BEFORE UPDATE row triggers, each with its current row as OLD.
    pub(crate) fn before_update_rows(
        &mut self,
        (table, qualified): (&str, bool),
        (columns, set): (&[ColumnSchema], &[String]),
        session_cfg: Option<&str>,
        planned: Vec<(usize, Vec<Value<'static>>)>,
        held: Option<HeldNulls<'_>>,
    ) -> Result<Vec<(usize, Vec<Value<'static>>)>, EngineError> {
        if planned.is_empty() || self.update_triggers(table, "BEFORE", set).is_empty() {
            return Ok(planned);
        }
        let olds: Vec<Vec<Value<'static>>> =
            match self.active_catalog().get_written(table, qualified) {
                Some(t) => planned
                    .iter()
                    .map(|(pos, _)| t.rows()[*pos].values.clone())
                    .collect(),
                None => return Ok(planned),
            };
        let positions: Vec<usize> = planned.iter().map(|(pos, _)| *pos).collect();
        let pending = planned
            .into_iter()
            .zip(olds)
            .map(|((p, n), o)| (p, n, o))
            .collect();
        let kept = self.refusing_trigger_writes((table, qualified), &positions, |e| {
            let mysql = e.sess().speaks_mysql;
            let how = (mysql, true, held);
            e.before_updates(table, (columns, set), session_cfg, pending, how)
        })?;
        Ok(kept.into_iter().map(|(pos, new, _)| (pos, new)).collect())
    }

    /// The DO UPDATE rows through `table`'s BEFORE UPDATE row triggers;
    /// `follow` when the INSERT inserts no row, which the reader would not be told of.
    pub(crate) fn before_upsert_updates(
        &mut self,
        table: &str,
        (columns, set): (&[ColumnSchema], &[String]),
        session_cfg: Option<&str>,
        pending: Vec<Upsert>,
        (mysql, follow): (bool, bool),
    ) -> Result<Vec<Upsert>, EngineError> {
        let how = (mysql, follow, None);
        self.before_updates(table, (columns, set), session_cfg, pending, how)
    }

    /// Rows through BEFORE UPDATE triggers; with `follow`, their queries
    /// see each row the statement has already changed; `held` settles the
    /// NULLs an UPDATE's SET left for them.
    fn before_updates(
        &mut self,
        table: &str,
        (columns, set): (&[ColumnSchema], &[String]),
        session_cfg: Option<&str>,
        pending: Vec<Upsert>,
        (mysql, follow, mut held): (bool, bool, Option<HeldNulls<'_>>),
    ) -> Result<Vec<Upsert>, EngineError> {
        let list = self.update_triggers(table, "BEFORE", set);
        if list.is_empty() || pending.is_empty() {
            return Ok(pending);
        }
        let (mut deferred, mut notices) = (Vec::new(), Vec::new());
        let mut kept = Vec::with_capacity(pending.len());
        let reader = self.reader_for(table, list.iter().map(|(fd, ..)| fd));
        let mut reader = if follow {
            reader.map(TriggerReader::caught_up)
        } else {
            reader
        };
        for (pos, new, old) in pending {
            let old_row = Row::new(old);
            let nulls = match &mut held {
                Some(h) => {
                    h.take_up(pos);
                    HeldNulls::of_statement(columns, &new, &list)?
                }
                None => Vec::new(),
            };
            let fired = self.fire_row_trigger_list_in(
                reader.as_ref(),
                (table, columns, &list),
                ("UPDATE", Timing::Before),
                (Some(Row::new(new)), Some(&old_row)),
                session_cfg,
                (&mut deferred, &mut notices),
            )?;
            if let Some(row) = fired {
                let mut one = [row.values];
                if let Some(h) = &mut held {
                    h.settle(pos, columns, &nulls, &mut one[0])?;
                }
                apply_generated_stored_columns(self, columns, &mut one, mysql)?;
                let [new] = one;
                if let Some(reader) = reader.as_mut().filter(|_| follow) {
                    reader.saw_update(pos, new.clone());
                }
                kept.push((pos, new, old_row.values));
            }
        }
        self.queue_raised(notices);
        self.execute_deferred_trigger_stmts(deferred, CancelToken::none())?;
        Ok(kept)
    }
}
