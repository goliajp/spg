//! BEFORE row triggers in PostgreSQL 18.6's order: ahead of every check,
//! so the row a trigger returns is the one held to NOT NULL, CHECK and the
//! keys, matched against ON CONFLICT and written. The row ON CONFLICT DO
//! UPDATE changes is an UPDATE's, with its BEFORE and AFTER UPDATE triggers.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, Row, Value};

use crate::dml::apply_generated_stored_columns;
use crate::trigger_reads::TriggerReader;
use crate::{CancelToken, Engine, EngineError};

/// An ON CONFLICT DO UPDATE's row: its position, the new values, the old.
pub(crate) type Upsert = (usize, Vec<Value<'static>>, Vec<Value<'static>>);

impl Engine {
    /// The proposed rows through `table`'s BEFORE INSERT row triggers: as
    /// they return them, a row returned as NULL left out. Without `follow`
    /// (ON CONFLICT, which decides a row's fate after all of them ran) the
    /// queries see the table only for the first row.
    pub(crate) fn before_insert_rows(
        &mut self,
        table: &str,
        triggers: &[(spg_storage::FunctionDef, String, String)],
        columns: &[ColumnSchema],
        session_cfg: Option<&str>,
        rows: Vec<Vec<Value<'static>>>,
        (mysql, follow): (bool, bool),
    ) -> Result<Vec<Vec<Value<'static>>>, EngineError> {
        if triggers.is_empty() {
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
        for values in rows {
            let fired = self.fire_row_trigger_list_in(
                reader.as_ref(),
                (table, columns, &list),
                ("INSERT", false),
                (Some(Row::new(values)), None),
                session_cfg,
                (&mut deferred, &mut notices),
            )?;
            match (&fired, reader.as_mut()) {
                (Some(r), Some(reader)) if follow => reader.saw_insert(r.values.clone()),
                (_, Some(reader)) => reader.fall_behind(),
                _ => {}
            }
            out.extend(fired.map(|r| r.values));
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
        mysql: bool,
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
        let pending = planned
            .into_iter()
            .zip(olds)
            .map(|((p, n), o)| (p, n, o))
            .collect();
        let kept =
            self.before_updates(table, (columns, set), session_cfg, pending, (mysql, true))?;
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
        self.before_updates(table, (columns, set), session_cfg, pending, (mysql, follow))
    }

    /// Rows through BEFORE UPDATE triggers; with `follow`, their queries
    /// see each row the statement has already changed.
    fn before_updates(
        &mut self,
        table: &str,
        (columns, set): (&[ColumnSchema], &[String]),
        session_cfg: Option<&str>,
        pending: Vec<Upsert>,
        (mysql, follow): (bool, bool),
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
            let fired = self.fire_row_trigger_list_in(
                reader.as_ref(),
                (table, columns, &list),
                ("UPDATE", false),
                (Some(Row::new(new)), Some(&old_row)),
                session_cfg,
                (&mut deferred, &mut notices),
            )?;
            if let Some(row) = fired {
                let mut one = [row.values];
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

    /// The DO UPDATE rows, written, through `table`'s AFTER UPDATE row
    /// triggers; `pairs` is (old, new).
    pub(crate) fn after_upsert_updates(
        &mut self,
        table: &str,
        (columns, set): (&[ColumnSchema], &[String]),
        session_cfg: Option<&str>,
        pairs: Vec<(Vec<Value<'static>>, Vec<Value<'static>>)>,
    ) -> Result<(), EngineError> {
        let list = self.update_triggers(table, "AFTER", set);
        if list.is_empty() {
            return Ok(());
        }
        let (mut deferred, mut notices) = (Vec::new(), Vec::new());
        // the rows are written: the table reads as the statement left it
        let reader = self.reader_for(table, list.iter().map(|(fd, ..)| fd));
        let reader = reader.map(TriggerReader::caught_up);
        for (old, new) in pairs {
            self.fire_row_trigger_list_in(
                reader.as_ref(),
                (table, columns, &list),
                ("UPDATE", true),
                (Some(Row::new(new)), Some(&Row::new(old))),
                session_cfg,
                (&mut deferred, &mut notices),
            )?;
        }
        self.queue_raised(notices);
        self.execute_deferred_trigger_stmts(deferred, CancelToken::none())
    }
}
