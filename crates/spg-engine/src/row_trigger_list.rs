//! A list of row triggers fired for one row, their queries read through a
//! reader the caller chose: one that has followed the statement row by row
//! answers a query of the table it writes, as PostgreSQL 18.6 does.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, Row};

use crate::trigger_reads::TriggerReader;
use crate::{Engine, EngineError, triggers};

/// The triggers of a list: function, UPDATE OF columns, WHEN, name.
pub(crate) type RowTriggerList = [(spg_storage::FunctionDef, Vec<String>, String, String)];

impl Engine {
    /// [`Engine::fire_row_trigger_list`], reading through `reader`.
    pub(crate) fn fire_row_trigger_list_in(
        &mut self,
        trigger_reader: Option<&TriggerReader>,
        (table_name, schema_cols, list): (&str, &[ColumnSchema], &RowTriggerList),
        (op, is_after): (&str, bool),
        (new_row, old_row): (Option<Row<'static>>, Option<&Row<'static>>),
        trigger_session_cfg: Option<&str>,
        (deferred, notices): (
            &mut Vec<triggers::DeferredEmbeddedStmt>,
            &mut Vec<(crate::NoticeSeverity, String)>,
        ),
    ) -> Result<Option<Row<'static>>, EngineError> {
        let mut row = new_row;
        // an `UPDATE OF` list was answered when `list` was taken
        for (fd, _, when, tgname) in list {
            if !self.when_holds(when, row.as_ref(), old_row, schema_cols)? {
                continue;
            }
            let raise_sink = triggers::NoticeSink::default();
            let fired = triggers::fire_row_trigger_reading(
                fd,
                (row.clone(), old_row),
                table_name,
                schema_cols,
                &[],
                trigger_session_cfg,
                is_after,
                &triggers::TgMeta {
                    op,
                    name: tgname,
                    level: "ROW",
                },
                Some(&raise_sink),
                trigger_reader,
            );
            notices.extend(raise_sink.into_inner());
            let (outcome, embedded) = fired.map_err(crate::triggers::trigger_error_to_engine)?;
            deferred.extend(embedded);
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
    /// row it inserted (not one ON CONFLICT updated), in order, reading the
    /// table as the statement left it.
    pub(crate) fn after_insert_rows(
        &mut self,
        (table, columns): (&str, &[ColumnSchema]),
        triggers: &[(spg_storage::FunctionDef, String, String)],
        session_cfg: Option<&str>,
        applied: &mut crate::dml::InsertApplied,
        notices: &mut Vec<(crate::NoticeSeverity, String)>,
    ) -> Result<(), EngineError> {
        if triggers.is_empty() {
            return Ok(());
        }
        let list: Vec<_> = (triggers.iter())
            .map(|(fd, when, name)| (fd.clone(), Vec::new(), when.clone(), name.clone()))
            .collect();
        let reader = self.reader_for(table, list.iter().map(|(fd, ..)| fd));
        let reader = reader.map(TriggerReader::caught_up);
        // a row ON CONFLICT updated carries a nonzero xmax
        let fresh: Vec<Row<'static>> = (applied.0.iter().zip(&applied.5))
            .filter(|(_, xmax)| **xmax == 0)
            .map(|(r, _)| Row::new(r.clone()))
            .collect();
        for row in fresh {
            self.fire_row_trigger_list_in(
                reader.as_ref(),
                (table, columns, &list),
                ("INSERT", true),
                (Some(row), None),
                session_cfg,
                (&mut applied.1, notices),
            )?;
        }
        Ok(())
    }
}
