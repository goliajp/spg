//! A foreign key's action on a child table's rows fires the child's row
//! triggers, as PostgreSQL 18.6 fires them for the statement the action
//! runs: BEFORE may change or skip each row, AFTER sees what was written.
//! What their bodies run waits in the statement's `FkWritten`, for the
//! points PostgreSQL runs it at.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{FunctionDef, Row, Value};

use crate::constraints::{FkChildAction, FkChildStep, RowImages};
use crate::{Engine, EngineError, StorageError};

/// A table's row triggers for one event and timing, as the firing loop takes them.
pub(crate) type TriggerList = Vec<(FunctionDef, Vec<String>, String, String)>;

/// The event a step's rows see: its deletes, or its rewrites.
pub(crate) fn event_of(step: &FkChildStep) -> &'static str {
    match step.action() {
        FkChildAction::Delete { .. } => "DELETE",
        _ => "UPDATE",
    }
}

/// The rows `action` writes in `t`: each position with its new values,
/// none for a row it deletes.
fn planned(
    t: &spg_storage::Table,
    action: &FkChildAction,
) -> Vec<(usize, Option<Vec<Value<'static>>>)> {
    let cells =
        |positions: &[usize], columns: &[usize], value: &dyn Fn(usize) -> Value<'static>| {
            let mut by_row: BTreeMap<usize, Vec<Value<'static>>> = BTreeMap::new();
            for (i, (&pos, &col)) in positions.iter().zip(columns).enumerate() {
                let row = by_row
                    .entry(pos)
                    .or_insert_with(|| t.rows()[pos].values.clone());
                if let Some(slot) = row.get_mut(col) {
                    *slot = value(i);
                }
            }
            by_row.into_iter().map(|(p, v)| (p, Some(v))).collect()
        };
    match action {
        FkChildAction::Delete { positions } => positions.iter().map(|&p| (p, None)).collect(),
        FkChildAction::SetNull { positions, columns } => {
            cells(positions, columns, &|_| Value::Null)
        }
        FkChildAction::SetDefault {
            positions,
            columns,
            defaults,
        } => cells(positions, columns, &|i| defaults[i].clone()),
    }
}

impl Engine {
    /// The row triggers on `table` for `event` at `timing`.
    pub(crate) fn fk_row_triggers(&self, table: &str, event: &str, timing: &str) -> TriggerList {
        if event == "UPDATE" {
            return self.snapshot_update_row_triggers(table, timing);
        }
        (self.snapshot_row_triggers(table, event, timing).into_iter())
            .map(|(fd, when, name)| (fd, Vec::new(), when, name))
            .collect()
    }

    /// Write `step` through the child's row triggers `before` and `after`;
    /// the rows it removed and the rows it rewrote.
    pub(crate) fn write_fk_rows(
        &mut self,
        step: &FkChildStep,
        mut before: TriggerList,
        mut after: TriggerList,
    ) -> Result<(Vec<Vec<Value<'static>>>, RowImages), EngineError> {
        let (table, event) = (step.child_table(), event_of(step));
        let missing = || {
            EngineError::Storage(StorageError::TableNotFound {
                name: String::from(table),
            })
        };
        let (columns, rows) = {
            let t = self.active_catalog().get(table).ok_or_else(missing)?;
            // an action's UPDATE sets its key columns: `UPDATE OF` asks
            // after those, not after what a BEFORE trigger changed
            if let FkChildAction::SetNull { columns, .. }
            | FkChildAction::SetDefault { columns, .. } = step.action()
            {
                let set = |f: &String| {
                    (columns.iter()).any(|&c| t.schema().columns[c].name.eq_ignore_ascii_case(f))
                };
                for list in [&mut before, &mut after] {
                    list.retain(|(_, of, ..)| of.is_empty() || of.iter().any(set));
                }
            }
            let rows: Vec<_> = (planned(t, step.action()).into_iter())
                .map(|(p, new)| (p, t.rows()[p].clone(), new.map(Row::new)))
                .collect();
            (t.schema().columns.clone(), rows)
        };
        let cfg = (self.sess().session_params)
            .get("default_text_search_config")
            .cloned();
        let (mut deferred, mut notices) = (Vec::new(), Vec::new());
        let mut kept: Vec<(usize, Row<'static>, Option<Row<'static>>)> = Vec::new();
        'rows: for (pos, old, mut new) in rows {
            for trigger in &before {
                // a DELETE trigger whose WHEN fails passes the row on
                if new.is_none()
                    && !crate::triggers::trigger_when_holds(&trigger.2, None, Some(&old), &columns)?
                {
                    continue;
                }
                let fired = self.fire_row_trigger_list(
                    table,
                    &columns,
                    core::slice::from_ref(trigger),
                    event,
                    false,
                    new.clone(),
                    Some(&old),
                    cfg.as_deref(),
                    &mut deferred,
                    &mut notices,
                )?;
                match fired {
                    None => continue 'rows,
                    Some(_) if event == "DELETE" => {}
                    row => new = row,
                }
            }
            kept.push((pos, old, new));
        }
        let t = self
            .active_catalog_mut()
            .get_mut(table)
            .ok_or_else(missing)?;
        let (mut removed, mut images) = (Vec::new(), Vec::new());
        if event == "DELETE" {
            let positions: Vec<usize> = kept.iter().map(|(p, ..)| *p).collect();
            let _ = t.delete_rows(&positions);
            removed = kept.iter().map(|(_, old, _)| old.values.clone()).collect();
        } else {
            for (pos, old, new) in &kept {
                let new = new.as_ref().map_or_else(Vec::new, |r| r.values.clone());
                t.update_row(*pos, new.clone())
                    .map_err(EngineError::Storage)?;
                images.push((*pos, old.values.clone(), new));
            }
        }
        let (mut after_deferred, mut after_notices) = (Vec::new(), Vec::new());
        for (_, old, new) in kept {
            self.fire_row_trigger_list(
                table,
                &columns,
                &after,
                event,
                true,
                new,
                Some(&old),
                cfg.as_deref(),
                &mut after_deferred,
                &mut after_notices,
            )?;
        }
        let w = &mut self.sess_mut().fk_written;
        w.row_before.extend(deferred);
        w.row_after.extend(after_deferred);
        w.notices.extend(notices);
        w.after_notices.extend(after_notices);
        Ok((removed, images))
    }
}
