//! The rows a foreign key's action writes in a child table, which that
//! table's AFTER statement triggers read as their transition tables, as
//! PostgreSQL 18.6 gives them.

use alloc::string::String;
use alloc::vec::Vec;
use core::mem::take;

use spg_storage::Value;

use super::{Frame, has_transitions};
use crate::constraints::{FkChildStep, RowImages};
use crate::dml::child_rows::Moved;
use crate::dml::fk_row_triggers::event_of;
use crate::triggers::DeferredEmbeddedStmt;
use crate::{CancelToken, Engine, EngineError, NoticeSeverity};

/// A child's AFTER row triggers for the rows one action wrote there: each
/// row's old values and new ones, none for a row it deleted.
#[derive(Debug)]
pub(crate) struct FkAfterRows {
    pub(crate) table: String,
    pub(crate) columns: Vec<spg_storage::ColumnSchema>,
    pub(crate) list: crate::dml::fk_row_triggers::TriggerList,
    pub(crate) event: &'static str,
    pub(crate) rows: Vec<(spg_storage::Row<'static>, Option<spg_storage::Row<'static>>)>,
}

/// What one statement's foreign-key actions wrote below it.
#[derive(Debug, Default)]
pub(crate) struct FkWritten {
    /// Each child table written, with the event its statement triggers see.
    pub(crate) children: Vec<(String, &'static str)>,
    /// The children whose BEFORE statement triggers have fired.
    pub(crate) before_fired: Vec<(String, &'static str)>,
    /// What the children's BEFORE row triggers ran and raised.
    pub(crate) row_before: Vec<DeferredEmbeddedStmt>,
    pub(crate) notices: Vec<(NoticeSeverity, String)>,
    /// The children's AFTER row triggers, run live once the statement is done.
    pub(crate) row_after: Vec<FkAfterRows>,
    /// The rows written in children with a trigger reading transition tables.
    frames: Vec<Frame>,
    /// The name the statement wrote for its table, and the key it bound.
    pub(crate) bound: Option<(String, String)>,
}

impl Engine {
    /// Apply `step` through the child's row triggers: the rows it removed and
    /// the rows it rewrote, kept too when a trigger there reads transition
    /// tables.
    pub(crate) fn apply_fk_step(
        &mut self,
        step: &FkChildStep,
        moved: &mut Moved,
    ) -> Result<(Vec<Vec<Value<'static>>>, RowImages), EngineError> {
        let (table, event) = (step.child_table(), event_of(step));
        if crate::bind_names::passed_over_as_910(self.active_catalog(), table) {
            return Ok((Vec::new(), Vec::new()));
        }
        let named = crate::bind_names::exact_name(self.active_catalog(), table);
        self.bump_table_change(&named);
        let keeps = (self.active_catalog().triggers().iter())
            .any(|t| t.table == table && has_transitions(t));
        let before = self.fk_row_triggers(step, "BEFORE");
        let after = self.fk_row_triggers(step, "AFTER");
        let (gone, images) = self.write_fk_rows(step, before, after, moved)?;
        self.count_writes(&named, 0, images.len(), gone.len());
        if keeps {
            let frames = &mut self.sess_mut().fk_written.frames;
            let i = match frames.iter().position(|f| f.table == table) {
                Some(i) => i,
                None => {
                    frames.push(Frame {
                        table: String::from(table),
                        ..Frame::default()
                    });
                    frames.len() - 1
                }
            };
            let frame = &mut frames[i];
            frame.deleted.extend(gone.iter().cloned());
            (frame.updated).extend(images.iter().map(|(_, o, n)| (o.clone(), n.clone())));
        }
        Ok((gone, images))
    }

    /// The AFTER triggers on the table keyed `child` for `event` once the
    /// statement is done: its row triggers reading transition tables, then
    /// its statement triggers, over the rows `written` holds for it (none,
    /// when it holds none).
    pub(crate) fn fire_fk_after(
        &mut self,
        child: &str,
        event: &str,
        written: &mut FkWritten,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        if self.active_catalog().get_by_key(child).is_none() {
            return self.fire_statement_triggers(child, &[event], "AFTER", cancel);
        }
        let key = String::from(child);
        // each child is reached once an event, so it takes its rows
        let written = written.frames.iter_mut().find(|fr| fr.table == key);
        let mut frame = Frame {
            table: key,
            ..Frame::default()
        };
        match (written, event) {
            (Some(f), "UPDATE") => frame.updated = take(&mut f.updated),
            (Some(f), "DELETE") => frame.deleted = take(&mut f.deleted),
            _ => {}
        }
        self.sess_mut().transitions.push(frame);
        let r = (|| {
            self.fire_transition_rows(child, cancel)?;
            self.fire_statement_triggers(child, &[event], "AFTER", cancel)
        })();
        self.end_transitions();
        r
    }
}
