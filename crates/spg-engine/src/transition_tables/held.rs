//! The rows a trigger's transition tables read, held in an internal table
//! of their own while the triggers fired for them run: each statement a
//! trigger runs, and each query its body reads, takes them through a CTE
//! naming that table, so they are written out once, not once per reader.

use alloc::string::String;
use alloc::vec::Vec;
use core::mem::take;

use spg_sql::ast::{Cte, CteBody, LimitExpr};
use spg_storage::persistent::PersistentVec;
use spg_storage::shadowing::MadeIn;
use spg_storage::{Catalog, ColumnSchema, Row, Table, TableSchema, Value};

use crate::dml::statement_names::{is_transition, transition};
use crate::{Engine, EngineError};

/// The rows a CTE over a held table reads, the held table's own.
pub(crate) struct HeldRows {
    /// The CTE reading none of them, for the columns it has.
    pub(crate) columns: Cte,
    rows: PersistentVec<Row<'static>>,
    bytes: u64,
}

impl HeldRows {
    /// What `cte` reads when it is a trigger's, over a held table of `cat`.
    pub(crate) fn of(cat: &Catalog, cte: &Cte) -> Option<Self> {
        let from = cte.body.as_select()?.from.as_ref()?;
        let name = from.primary.name.as_str();
        let held = is_transition(name).then(|| cat.get(name)).flatten()?;
        let trigger = super::cte(&cte.name, name).ok()?;
        if trigger != *cte || !cat.is_statement_table(&held.schema().name) {
            return None;
        }
        let mut columns = trigger;
        if let CteBody::Select(s) = &mut columns.body {
            s.limit = Some(LimitExpr::Literal(0));
        }
        Some(Self {
            columns,
            rows: held.rows().clone(),
            bytes: held.hot_bytes(),
        })
    }

    /// Give `table`, made for the CTE, the same rows.
    pub(crate) fn put_in(self, table: &mut Table) {
        table.set_rows_and_rebuild_indices(self.rows, self.bytes);
    }
}

fn give<T: Clone + Default>(rows: &mut T, keep: bool) -> T {
    if keep { rows.clone() } else { take(rows) }
}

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
        let held = transition(&alloc::format!(
            "{slot}_{at}_{}_{side}",
            event.to_ascii_lowercase()
        ));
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
        // the frame gives its rows up: from here on they are read by this name.
        // a held COPY's frame keeps them, its row triggers read it at the end
        let keep = self.sess().copy_hold.as_deref() == Some(table);
        let frame = &mut self.sess_mut().transitions[at];
        let rows: Vec<Vec<Value<'static>>> = match (event, old) {
            ("INSERT", false) => give(&mut frame.inserted, keep),
            ("DELETE", true) => give(&mut frame.deleted, keep),
            ("UPDATE", true) => (frame.updated.iter_mut())
                .map(|(o, _)| give(o, keep))
                .collect(),
            ("UPDATE", false) => (frame.updated.iter_mut())
                .map(|(_, n)| give(n, keep))
                .collect(),
            _ => Vec::new(),
        };
        let cat = self.active_catalog_mut();
        cat.create_statement_table(TableSchema::new(held.clone(), columns), MadeIn::Written)
            .map_err(EngineError::Storage)?;
        let t = cat
            .get_mut(&held)
            .ok_or_else(|| EngineError::Internal(alloc::format!("transition table {held}")))?;
        for row in rows {
            t.insert(Row::new(row)).map_err(EngineError::Storage)?;
        }
        self.sess_mut().transitions[at].held.push(held.clone());
        Ok(held)
    }
}
