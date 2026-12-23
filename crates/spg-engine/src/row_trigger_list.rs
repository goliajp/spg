//! A list of row triggers fired for one row, their queries read through a
//! reader the caller chose: one that has followed the statement row by row
//! answers a query of the table it writes, as PostgreSQL 18.6 does.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, Row};

use crate::trigger_reads::TriggerReader;
use crate::{Engine, EngineError, triggers};

/// When a row trigger runs and whether its SQL goes through the engine at once.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Timing {
    Before,
    BeforeLive,
    After,
    AfterLive,
}

/// The triggers of a list: function, UPDATE OF columns, WHEN, name.
pub(crate) type RowTriggerList = [(spg_storage::FunctionDef, Vec<String>, String, String)];

impl Engine {
    /// One row through one list of row triggers, their queries reading
    /// through `trigger_reader`: the row they leave, or none when a BEFORE
    /// trigger returned NULL and the row is skipped.
    pub(crate) fn fire_row_trigger_list_in(
        &mut self,
        trigger_reader: Option<&TriggerReader>,
        (table_name, schema_cols, list): (&str, &[ColumnSchema], &RowTriggerList),
        (op, timing): (&str, Timing),
        (new_row, old_row): (Option<Row<'static>>, Option<&Row<'static>>),
        trigger_session_cfg: Option<&str>,
        (deferred, notices): (
            &mut Vec<triggers::DeferredEmbeddedStmt>,
            &mut Vec<(crate::NoticeSeverity, String)>,
        ),
    ) -> Result<Option<Row<'static>>, EngineError> {
        let mut row = new_row;
        let is_after = matches!(timing, Timing::After | Timing::AfterLive);
        let types = self.parse_types();
        // an `UPDATE OF` list was answered when `list` was taken
        for (fd, _, when, tgname) in list {
            if !self.when_holds(when, row.as_ref(), old_row, schema_cols)? {
                continue;
            }
            if fd.language == crate::mysql_triggers::LANGUAGE {
                let at = (trigger_reader, table_name);
                row = self.fire_mysql_trigger(at, fd, (row, old_row), schema_cols)?;
                continue;
            }
            let meta = triggers::TgMeta {
                op,
                name: tgname,
                level: "ROW",
                depth: self.firing_depth(),
            };
            let outcome = if matches!(timing, Timing::BeforeLive | Timing::AfterLive) {
                if timing == Timing::BeforeLive {
                    Self::check_trigger_sql_depth(meta.depth - 1, &fd.name)?;
                }
                self.queue_raised(core::mem::take(notices));
                let label = crate::plpgsql::routine_label(fd);
                let at = (table_name, schema_cols, trigger_session_cfg);
                let rows = (row.clone(), old_row);
                let outcome = self.trigger_deeper(|e| {
                    e.reading_latest(|e| {
                        e.run_plpgsql_live((&label, true, Some(fd.older_release)), |h| {
                            h.trace.body_of(fd);
                            triggers::fire_row_trigger_live(fd, rows, at, (is_after, &meta), h)
                        })
                    })
                })?;
                if is_after {
                    continue;
                }
                outcome
            } else {
                let raise_sink = triggers::NoticeSink::default();
                let fired = triggers::fire_row_trigger_reading(
                    fd,
                    (row.clone(), old_row),
                    table_name,
                    schema_cols,
                    &[],
                    trigger_session_cfg,
                    is_after,
                    &meta,
                    Some(&raise_sink),
                    (trigger_reader, &types),
                );
                notices.extend(raise_sink.into_inner());
                let (outcome, embedded) =
                    fired.map_err(crate::triggers::trigger_error_to_engine)?;
                deferred.extend(embedded);
                outcome
            };
            match outcome {
                triggers::TriggerOutcome::Row(r) => row = Some(r),
                // an AFTER trigger's NULL skips nothing: the rest still fire
                triggers::TriggerOutcome::Skip if is_after => {}
                triggers::TriggerOutcome::Skip => return Ok(None),
            }
        }
        Ok(row)
    }
}

impl Engine {
    /// An INSERT's AFTER row triggers, once its rows are written: for each
    /// row, in order, the INSERT triggers, or the UPDATE ones when ON
    /// CONFLICT updated it; run live.
    pub(crate) fn after_insert_rows(
        &mut self,
        (table, columns): (&str, &[ColumnSchema]),
        (inserts, updates): (
            &[(spg_storage::FunctionDef, String, String)],
            &RowTriggerList,
        ),
        session_cfg: Option<&str>,
        applied: &mut crate::dml::InsertApplied,
        notices: &mut Vec<(crate::NoticeSeverity, String)>,
    ) -> Result<(), EngineError> {
        if inserts.is_empty() && updates.is_empty() {
            return Ok(());
        }
        let inserts: Vec<_> = (inserts.iter())
            .map(|(fd, when, name)| (fd.clone(), Vec::new(), when.clone(), name.clone()))
            .collect();
        // a row ON CONFLICT updated carries a nonzero xmax
        let rows: Vec<_> = (applied.0.iter().zip(&applied.4).zip(&applied.5))
            .map(|((new, old), xmax)| {
                let old = (*xmax != 0).then(|| Row::new(old.clone()));
                (Row::new(new.clone()), old)
            })
            .collect();
        for (new, old) in rows {
            let (list, event) = match old {
                Some(_) => (updates, "UPDATE"),
                None => (inserts.as_slice(), "INSERT"),
            };
            self.fire_row_trigger_list_in(
                None,
                (table, columns, list),
                (event, Timing::AfterLive),
                (Some(new), old.as_ref()),
                session_cfg,
                (&mut applied.1, notices),
            )?;
        }
        Ok(())
    }
}
