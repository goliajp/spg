//! The rows a trigger's transition tables read, held in an internal table
//! of their own while the triggers fired for them run: each statement a
//! trigger runs, and each query its body reads, takes them through a CTE
//! naming that table, so they are written out once, not once per reader.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, TableSchema, Value};

use crate::{Engine, EngineError};

impl Engine {
    /// The internal table holding one side (`old`) of `event`'s rows from
    /// the frame at `at` on `table` (a key), written the first time asked.
    pub(super) fn hold(
        &mut self,
        table: &str,
        at: usize,
        event: &str,
        old: bool,
    ) -> Result<String, EngineError> {
        let slot = self.resolved_session_slot().map_or(0, |s| s + 1);
        let side = if old { "old" } else { "new" };
        let held = alloc::format!(
            "__spg_transition_{slot}_{at}_{}_{side}",
            event.to_ascii_lowercase()
        );
        if self.sess().transitions[at].held.contains(&held) {
            return Ok(held);
        }
        let columns: Vec<ColumnSchema> = match self.active_catalog().get(table) {
            Some(t) => (t.schema().columns.iter())
                .map(|c| {
                    let mut kept = ColumnSchema::new(c.name.clone(), c.ty, true);
                    kept.collation_name.clone_from(&c.collation_name);
                    kept.collation_oid = c.collation_oid;
                    kept.user_enum_type.clone_from(&c.user_enum_type);
                    kept.user_domain_type.clone_from(&c.user_domain_type);
                    kept.user_composite_type.clone_from(&c.user_composite_type);
                    kept
                })
                .collect(),
            None => Vec::new(),
        };
        let frame = &self.sess().transitions[at];
        let rows: Vec<Vec<Value<'static>>> = match (event, old) {
            ("INSERT", false) => frame.inserted.clone(),
            ("DELETE", true) => frame.deleted.clone(),
            ("UPDATE", true) => frame.updated.iter().map(|(o, _)| o.clone()).collect(),
            ("UPDATE", false) => frame.updated.iter().map(|(_, n)| n.clone()).collect(),
            _ => Vec::new(),
        };
        let cat = self.active_catalog_mut();
        cat.create_statement_table(TableSchema::new(held.clone(), columns))
            .map_err(EngineError::Storage)?;
        let t = cat
            .get_mut(&held)
            .ok_or_else(|| EngineError::Internal(alloc::format!("transition table {held}")))?;
        for row in rows {
            t.insert(spg_storage::Row::new(row))
                .map_err(EngineError::Storage)?;
        }
        self.sess_mut().transitions[at].held.push(held.clone());
        Ok(held)
    }
}
