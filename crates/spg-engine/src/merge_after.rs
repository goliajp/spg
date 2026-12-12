//! MERGE's AFTER row triggers, as PostgreSQL 18.6 fires them: once every
//! action is written, in the order the source rows took their actions.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, Row, Value};

use crate::{CancelToken, Engine, EngineError};

/// An action that was written: an UPDATE's new values and old row, a
/// DELETE's old row, an INSERT's stored row.
pub(crate) enum MergeFired {
    Update(Vec<Value<'static>>, Row<'static>),
    Delete(Row<'static>),
    Insert(Vec<Value<'static>>),
}

type RowTriggers = Vec<(spg_storage::FunctionDef, Vec<String>, String, String)>;

impl Engine {
    fn after_row_triggers(&self, table: &str, event: &str) -> RowTriggers {
        (self
            .snapshot_row_triggers(table, event, "AFTER")
            .into_iter())
        .map(|(fd, when, name)| (fd, Vec::new(), when, name))
        .collect()
    }

    /// What runs once every action is written: the keys' actions (`keys`),
    /// then the AFTER row triggers. Where the statement reads on after them
    /// (`reads_on`, a RETURNING) the SET LOCALs they made end here.
    pub(crate) fn merge_after_part(
        &mut self,
        table: (&str, &[ColumnSchema]),
        keys: impl FnOnce(&mut Self) -> Result<(), EngineError>,
        (cfg, fired, set): (Option<&str>, &[MergeFired], &[String]),
        (cancel, reads_on): (CancelToken<'_>, bool),
    ) -> Result<(), EngineError> {
        let mark = crate::routine_settings::locals_mark();
        keys(self)?;
        self.merge_after_rows(table, cfg, fired, set, cancel)?;
        self.end_after_part(mark, reads_on);
        Ok(())
    }

    /// `set`: the columns the UPDATE actions set.
    fn merge_after_rows(
        &mut self,
        (table, columns): (&str, &[ColumnSchema]),
        session_cfg: Option<&str>,
        fired: &[MergeFired],
        set: &[String],
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let updated = self.update_triggers(table, "AFTER", set);
        let deleted = self.after_row_triggers(table, "DELETE");
        let inserted = self.after_row_triggers(table, "INSERT");
        if updated.is_empty() && deleted.is_empty() && inserted.is_empty() {
            return Ok(());
        }
        let (mut deferred, mut notices) = (Vec::new(), Vec::new());
        for event in fired {
            let (list, op, new, old) = match event {
                MergeFired::Update(new, old) => {
                    (&updated, "UPDATE", Some(Row::new(new.clone())), Some(old))
                }
                MergeFired::Delete(old) => (&deleted, "DELETE", None, Some(old)),
                MergeFired::Insert(new) => (&inserted, "INSERT", Some(Row::new(new.clone())), None),
            };
            // once every action is written, live, as an UPDATE's are
            self.fire_row_trigger_list_in(
                None,
                (table, columns, list),
                (op, crate::row_trigger_list::Timing::AfterLive),
                (new, old),
                session_cfg,
                (&mut deferred, &mut notices),
            )?;
        }
        self.queue_raised(notices);
        self.execute_deferred_trigger_stmts(deferred, cancel)
    }
}
