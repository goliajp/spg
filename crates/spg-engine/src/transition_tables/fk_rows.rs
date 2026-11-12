//! The rows a foreign key's action writes in a child table, which that
//! table's AFTER statement triggers read as their transition tables, as
//! PostgreSQL 18.6 gives them.

use alloc::string::String;
use alloc::vec::Vec;

use super::{Frame, has_transitions};
use crate::constraints::{FkChildStep, RowImages, apply_fk_child_step};
use crate::{Engine, EngineError};

/// What one statement's foreign-key actions wrote below it.
#[derive(Debug, Default)]
pub(crate) struct FkWritten {
    /// Each child table written, with the event its statement triggers see.
    pub(crate) children: Vec<(String, &'static str)>,
    /// The rows written in children with a trigger reading transition tables.
    frames: Vec<Frame>,
}

impl Engine {
    /// Apply `step`, keeping the rows it removes or rewrites when a trigger
    /// on its table reads transition tables.
    pub(crate) fn apply_fk_step(&mut self, step: &FkChildStep) -> Result<RowImages, EngineError> {
        let table = step.child_table();
        let keeps = (self.active_catalog().triggers().iter())
            .any(|t| t.table == table && has_transitions(t));
        let gone: Vec<_> = match (keeps, step.deletes()) {
            (true, Some((_, positions))) => match self.active_catalog().get(table) {
                Some(t) => (positions.iter())
                    .map(|&p| t.rows()[p].values.clone())
                    .collect(),
                None => Vec::new(),
            },
            _ => Vec::new(),
        };
        let images = apply_fk_child_step(self.active_catalog_mut(), step)?;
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
            frame.deleted.extend(gone);
            (frame.updated).extend(images.iter().map(|(_, o, n)| (o.clone(), n.clone())));
        }
        Ok(images)
    }

    /// Run `f` with the rows `written` holds for `table` as the frame its
    /// transition tables read, an empty one when it holds none.
    pub(crate) fn with_fk_frame<R>(
        &mut self,
        table: &str,
        written: &FkWritten,
        f: impl FnOnce(&mut Self) -> Result<R, EngineError>,
    ) -> Result<R, EngineError> {
        let Some(key) = self.table_key(table) else {
            return f(self);
        };
        let frame = match written.frames.iter().find(|fr| fr.table == key) {
            Some(fr) => Frame {
                table: key,
                inserted: Vec::new(),
                updated: fr.updated.clone(),
                deleted: fr.deleted.clone(),
            },
            None => Frame {
                table: key,
                ..Frame::default()
            },
        };
        self.sess_mut().transitions.push(frame);
        let r = f(self);
        self.end_transitions();
        r
    }
}
