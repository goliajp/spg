//! A materialized view kept up to date from the changes buffered on its
//! base table: applied to the view's rows in arrival order, instead of
//! recomputing it.

use alloc::vec::Vec;

use spg_sql::ast::{SelectItem, SelectStatement};
use spg_storage::{Row, RowChange, StorageError, Table, Value};

use crate::{ColumnSchema, Engine, EngineError, eval};

/// The base a view's projection and WHERE read a buffered row as.
struct Base<'b> {
    cols: Vec<ColumnSchema>,
    alias: alloc::string::String,
    body: &'b SelectStatement,
}

impl Engine {
    /// Apply buffered changes to a single-table projection view in arrival
    /// order: inserts through the projection, deletes through the row map.
    /// `Ok(None)` when the buffer cannot be applied incrementally, or when a
    /// change in it raises before its row is stored. A buffered change may be
    /// older than the base's rows; the full refresh that follows reads those,
    /// and so answers as recovery and a follower, which buffer the changes
    /// the log replays, do.
    pub(super) fn apply_matview_delta_ordered(
        &mut self,
        name: &str,
        body: &SelectStatement,
        buf: &[RowChange],
    ) -> Result<Option<usize>, EngineError> {
        let needs_map = buf.iter().any(|c| !matches!(c, RowChange::Insert { .. }));
        if needs_map {
            let Some((expected, _)) = self.world.matview_row_map.get(name) else {
                return Ok(None);
            };
            let live = self
                .active_catalog()
                .get(name)
                .map(|t| t.rows().len())
                .unwrap_or(usize::MAX);
            if live != *expected {
                // A vacuum (or anything else) moved the backing rows.
                self.world.matview_row_map.remove(name);
                return Ok(None);
            }
        }
        let base = self
            .world
            .matview_maintainable
            .get(name)
            .cloned()
            .expect("caller checked registration");
        let cols = self
            .active_catalog()
            .get_by_key(&base)
            .ok_or_else(|| {
                EngineError::Unsupported(alloc::format!(
                    "materialized view {name:?} base table {base:?} missing"
                ))
            })?
            .schema()
            .columns
            .clone();
        let alias = body
            .from
            .as_ref()
            .map(|f| (f.primary.alias.clone()).unwrap_or_else(|| f.primary.name.clone()))
            .unwrap_or(base);
        let base = Base { cols, alias, body };
        let mut applied = 0usize;
        for ch in buf {
            match self.apply_matview_change(name, &base, ch) {
                Ok(n) => applied += n,
                Err(_) => return Ok(None),
            }
        }
        Ok(Some(applied))
    }

    /// One buffered change applied to view `name`: how many view rows it
    /// added, replaced or removed.
    fn apply_matview_change(
        &mut self,
        name: &str,
        base: &Base<'_>,
        ch: &RowChange,
    ) -> Result<usize, EngineError> {
        match ch {
            RowChange::Insert { row, rowid, .. } => {
                if !self.matview_keeps(base, row)? {
                    return Ok(0);
                }
                let vals = self.matview_project(base, row)?;
                let table = backing(self, name)?;
                table.insert(Row::new(vals)).map_err(EngineError::Storage)?;
                let new_pos = table.rows().len() - 1;
                if let Some((expected, map)) = self.world.matview_row_map.get_mut(name) {
                    map.insert(rowid.0, new_pos);
                    *expected += 1;
                }
                Ok(1)
            }
            RowChange::Delete { rowids, .. } | RowChange::Tombstone { rowids, .. } => {
                // tombstone the view row rather than remove it: O(1), and every
                // position the map holds stays where it is
                let mut removed = 0;
                for rid in rowids {
                    let Some((_, map)) = self.world.matview_row_map.get_mut(name) else {
                        unreachable!("needs_map gated above");
                    };
                    // a base row the WHERE filtered out: the view never held it
                    let Some(pos) = map.remove(&rid.0) else {
                        continue;
                    };
                    let v = self.writer_version_for_current_stmt();
                    let _ = backing(self, name)?.mark_row_deleted(pos, v);
                    removed += 1;
                }
                Ok(removed)
            }
            // four quadrants of (was the OLD row in the view?) x (does the NEW row
            // pass the WHERE?): in-place replacement keeps the map untouched; a row
            // leaving the view is tombstoned; a row entering appends and is recorded
            RowChange::Update { new_row, rowid, .. } => {
                let row = Row::new(new_row.clone());
                let keep = self.matview_keeps(base, &row)?;
                let old_pos = self
                    .world
                    .matview_row_map
                    .get(name)
                    .and_then(|(_, m)| m.get(&rowid.0).copied());
                match (old_pos, keep) {
                    (Some(pos), true) => {
                        let vals = self.matview_project(base, &row)?;
                        let table = backing(self, name)?;
                        table.update_row(pos, vals).map_err(EngineError::Storage)?;
                    }
                    (Some(pos), false) => {
                        let (_, map) = (self.world.matview_row_map.get_mut(name))
                            .expect("needs_map gated above");
                        map.remove(&rowid.0);
                        let v = self.writer_version_for_current_stmt();
                        let _ = backing(self, name)?.mark_row_deleted(pos, v);
                    }
                    (None, true) => {
                        let vals = self.matview_project(base, &row)?;
                        let table = backing(self, name)?;
                        table.insert(Row::new(vals)).map_err(EngineError::Storage)?;
                        let new_pos = table.rows().len() - 1;
                        let (expected, map) = (self.world.matview_row_map.get_mut(name))
                            .expect("needs_map gated above");
                        map.insert(rowid.0, new_pos);
                        *expected += 1;
                    }
                    (None, false) => return Ok(0),
                }
                Ok(1)
            }
        }
    }

    /// Whether the view's WHERE keeps base row `row`.
    fn matview_keeps(&self, base: &Base<'_>, row: &Row<'static>) -> Result<bool, EngineError> {
        let Some(w) = &base.body.where_ else {
            return Ok(true);
        };
        let ctx = self.ev_ctx(&base.cols, Some(base.alias.as_str()));
        let cond = eval::eval_expr(w, row, &ctx).map_err(EngineError::Eval)?;
        crate::eval::predicate_is_true(&cond, "WHERE", ctx.mysql_dialect).map_err(EngineError::Eval)
    }

    /// The view row base row `row` projects to, as the view may store it.
    fn matview_project(
        &self,
        base: &Base<'_>,
        row: &Row<'static>,
    ) -> Result<Vec<Value<'static>>, EngineError> {
        let ctx = self.ev_ctx(&base.cols, Some(base.alias.as_str()));
        let mut vals = Vec::with_capacity(base.body.items.len());
        for item in &base.body.items {
            let SelectItem::Expr { expr, .. } = item else {
                unreachable!("registration admits Expr items only");
            };
            vals.push(eval::eval_expr(expr, row, &ctx).map_err(EngineError::Eval)?);
        }
        crate::zero_refusal::refuse_stored_records(&vals)?;
        Ok(vals)
    }
}

/// The table view `name` keeps its rows in.
fn backing<'e>(e: &'e mut Engine, name: &str) -> Result<&'e mut Table, EngineError> {
    e.active_catalog_mut().get_mut(name).ok_or_else(|| {
        EngineError::Storage(StorageError::Corrupt(alloc::format!(
            "materialized view {name:?} backing table missing"
        )))
    })
}
