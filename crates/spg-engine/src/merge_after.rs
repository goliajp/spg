//! MERGE's AFTER row triggers, as PostgreSQL 18.6 fires them: once every
//! action is written, in the order the source rows took their actions.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, Row, Value};

use crate::{CancelToken, Engine, EngineError};

/// An action a source row took: on the target row at a position, or the
/// INSERT action numbered so.
pub(crate) enum MergeEvent {
    Update(usize),
    Delete(usize),
    Insert(usize),
}

/// What the actions wrote: an UPDATE's new values and old row, a DELETE's
/// old row (by target position), an INSERT's stored row (by its number).
#[derive(Default)]
pub(crate) struct MergeWritten {
    pub updates: BTreeMap<usize, (Vec<Value<'static>>, Row<'static>)>,
    pub deletes: BTreeMap<usize, Row<'static>>,
    pub inserts: BTreeMap<usize, Vec<Value<'static>>>,
    /// The columns the UPDATE actions set.
    pub set: Vec<String>,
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

    pub(crate) fn merge_after_rows(
        &mut self,
        (table, columns): (&str, &[ColumnSchema]),
        session_cfg: Option<&str>,
        order: &[MergeEvent],
        written: &MergeWritten,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let updated = self.update_triggers(table, "AFTER", &written.set);
        let deleted = self.after_row_triggers(table, "DELETE");
        let inserted = self.after_row_triggers(table, "INSERT");
        if updated.is_empty() && deleted.is_empty() && inserted.is_empty() {
            return Ok(());
        }
        let (mut deferred, mut notices) = (Vec::new(), Vec::new());
        for event in order {
            let (list, op, new, old) = match event {
                MergeEvent::Update(pos) => match written.updates.get(pos) {
                    Some((new, old)) => {
                        (&updated, "UPDATE", Some(Row::new(new.clone())), Some(old))
                    }
                    None => continue,
                },
                MergeEvent::Delete(pos) => match written.deletes.get(pos) {
                    Some(old) => (&deleted, "DELETE", None, Some(old)),
                    None => continue,
                },
                MergeEvent::Insert(i) => match written.inserts.get(i) {
                    Some(new) => (&inserted, "INSERT", Some(Row::new(new.clone())), None),
                    None => continue,
                },
            };
            self.fire_row_trigger_list(
                table,
                columns,
                list,
                op,
                true,
                new,
                old,
                session_cfg,
                &mut deferred,
                &mut notices,
            )?;
        }
        self.queue_raised(notices);
        self.execute_deferred_trigger_stmts(deferred, cancel)
    }
}
