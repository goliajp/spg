//! Which UPDATE row triggers an UPDATE fires, as PostgreSQL 18.6 decides
//! `UPDATE OF col`: by the columns the statement writes, whatever their
//! values. Those are the columns it sets and the stored generated columns
//! computed from them, or every stored generated column when a BEFORE
//! UPDATE row trigger, which may change any column, is on the table.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::ColumnSchema;

use crate::Engine;
use crate::dml::fk_row_triggers::TriggerList;

/// Whether the stored generated column `c` reads any of `set`.
fn computed_from(c: &ColumnSchema, set: &[String]) -> bool {
    let Some(Ok(e)) = (c.generated_stored_expr.as_deref()).map(spg_sql::parser::parse_expression)
    else {
        return false;
    };
    let mut refs = Vec::new();
    crate::explain::collect_column_refs(&e, &mut refs);
    (refs.iter()).any(|r| set.iter().any(|s| s.eq_ignore_ascii_case(&r.name)))
}

impl Engine {
    /// The UPDATE row triggers on `table` at `timing` an UPDATE setting
    /// `set` fires, each firing whatever its row's values.
    pub(crate) fn update_triggers(&self, table: &str, timing: &str, set: &[String]) -> TriggerList {
        let list = self.snapshot_update_row_triggers(table, timing);
        if list.iter().all(|(_, of, ..)| of.is_empty()) {
            return list;
        }
        let any = !self
            .snapshot_update_row_triggers(table, "BEFORE")
            .is_empty();
        let mut written: Vec<String> = set.to_vec();
        if let Some(t) = self.active_catalog().get(table) {
            (t.schema().columns.iter())
                .filter(|c| c.generated_stored_expr.is_some() && (any || computed_from(c, set)))
                .for_each(|c| written.push(c.name.clone()));
        }
        (list.into_iter())
            .filter(|(_, of, ..)| {
                of.is_empty()
                    || of
                        .iter()
                        .any(|c| written.iter().any(|w| w.eq_ignore_ascii_case(c)))
            })
            .map(|(fd, _, when, name)| (fd, Vec::new(), when, name))
            .collect()
    }
}
