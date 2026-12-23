//! A foreign key's action on a child table's rows fires the child's row
//! triggers, as PostgreSQL 18.6 fires them for the statement the action
//! runs: BEFORE may change or skip each row, AFTER sees what was written.
//! What their bodies run waits in the statement's `FkWritten`, for the
//! points PostgreSQL runs it at.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{FunctionDef, Row, Value};

use super::child_rows::Moved;
use crate::constraints::{FkChildAction, FkChildStep, RowImages};
use crate::transition_tables::FkAfterRows;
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

/// The rows `action` writes in `t`: each position, as `now` says it stands,
/// with its new values, none for a row it deletes.
fn planned(
    t: &spg_storage::Table,
    action: &FkChildAction,
    now: &dyn Fn(usize) -> usize,
) -> Vec<(usize, Option<Vec<Value<'static>>>)> {
    let cells =
        |positions: &[usize], columns: &[usize], value: &dyn Fn(usize) -> Value<'static>| {
            let mut by_row: BTreeMap<usize, Vec<Value<'static>>> = BTreeMap::new();
            for (i, (&pos, &col)) in positions.iter().zip(columns).enumerate() {
                let pos = now(pos);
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
        FkChildAction::Delete { positions } => positions.iter().map(|&p| (now(p), None)).collect(),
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
    /// The child's row triggers at `timing` that `step` fires: an action's
    /// UPDATE sets the key columns, which `UPDATE OF` asks after. A
    /// MySQL's foreign key actions do not run trigger bodies. Keep legacy
    /// BEFORE DELETE entries so the cascade can preserve their outcome.
    pub(crate) fn fk_row_triggers(&self, step: &FkChildStep, timing: &str) -> TriggerList {
        let table = step.child_table();
        let named = crate::bind_names::exact_name(self.active_catalog(), table);
        if let FkChildAction::SetNull { columns, .. } | FkChildAction::SetDefault { columns, .. } =
            step.action()
        {
            let set: Vec<String> = match self.active_catalog().get_by_key(table) {
                Some(t) => (columns.iter())
                    .map(|&c| t.schema().columns[c].name.clone())
                    .collect(),
                None => Vec::new(),
            };
            let mut fired = self.update_triggers(&named, timing, &set);
            fired.retain(|(fd, ..)| fd.language != crate::mysql_triggers::LANGUAGE);
            return fired;
        }
        (self
            .snapshot_row_triggers(&named, "DELETE", timing)
            .into_iter())
        .filter(|(fd, ..)| timing != "AFTER" || fd.language != crate::mysql_triggers::LANGUAGE)
        .map(|(fd, when, name)| (fd, Vec::new(), when, name))
        .collect()
    }

    /// Write `step` through the child's row triggers `before` and `after`;
    /// the rows it removed and the rows it rewrote.
    pub(crate) fn write_fk_rows(
        &mut self,
        step: &FkChildStep,
        before: TriggerList,
        after: TriggerList,
        moved: &mut Moved,
    ) -> Result<(Vec<Vec<Value<'static>>>, RowImages), EngineError> {
        let (table, event) = (step.child_table(), event_of(step));
        let missing = || {
            EngineError::Storage(StorageError::TableNotFound {
                name: String::from(table),
            })
        };
        let own = self.writer_version_for_current_stmt();
        let (columns, rows) = {
            let t = self
                .active_catalog()
                .get_by_key(table)
                .ok_or_else(missing)?;
            let rows: Vec<_> = (planned(t, step.action(), &|p| moved.now(table, p)).into_iter())
                // one the statement's own triggers changed meanwhile is theirs
                .filter(|(p, _)| !crate::read_view::changed_here(t, *p, Some(own)))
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
                if new.is_none() && !self.when_holds(&trigger.2, None, Some(&old), &columns)? {
                    continue;
                }
                if trigger.0.language == crate::mysql_triggers::LANGUAGE {
                    // committed statement logs depend on this child row surviving
                    self.require_mysql_trigger_account(&trigger.0)?;
                    continue 'rows;
                }
                let reader = self.reader_at(table, [&trigger.0]);
                let fired = self.fire_row_trigger_list_in(
                    reader.as_ref(),
                    (table, &columns, core::slice::from_ref(trigger)),
                    (event, crate::row_trigger_list::Timing::Before),
                    (new.clone(), Some(&old)),
                    cfg.as_deref(),
                    (&mut deferred, &mut notices),
                )?;
                match fired {
                    None => continue 'rows,
                    Some(_) if event == "DELETE" => {}
                    row => new = row,
                }
            }
            kept.push((pos, old, new));
        }
        if let FkChildAction::SetNull { positions, columns }
        | FkChildAction::SetDefault {
            positions, columns, ..
        } = step.action()
        {
            moved.note_set(table, positions, columns);
        }
        let written = self.write_child_rows(table, &kept, moved)?;
        let (mut removed, mut images) = (Vec::new(), Vec::new());
        for ((_, old, new), at) in kept.iter().zip(written) {
            match new {
                None => removed.push(old.values.clone()),
                Some(new) => images.push((at, old.values.clone(), new.values.clone())),
            }
        }
        let w = &mut self.sess_mut().fk_written;
        w.row_before.extend(deferred);
        w.notices.extend(notices);
        if !after.is_empty() {
            w.row_after.push(FkAfterRows {
                table: String::from(table),
                columns,
                list: after,
                event,
                rows: kept.into_iter().map(|(_, old, new)| (old, new)).collect(),
            });
        }
        Ok((removed, images))
    }

    /// The children's AFTER row triggers once the statement is done, run
    /// live as the statement's own are: a write in one is seen by the query
    /// after it, and by the next trigger.
    pub(crate) fn fire_fk_after_rows(
        &mut self,
        fired: Vec<FkAfterRows>,
        cancel: crate::CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let cfg = (self.sess().session_params)
            .get("default_text_search_config")
            .cloned();
        let (mut deferred, mut notices) = (Vec::new(), Vec::new());
        for f in fired {
            for (old, new) in f.rows {
                self.fire_row_trigger_list_in(
                    None,
                    (&f.table, &f.columns, &f.list),
                    (f.event, crate::row_trigger_list::Timing::AfterLive),
                    (new, Some(&old)),
                    cfg.as_deref(),
                    (&mut deferred, &mut notices),
                )?;
            }
        }
        self.queue_raised(notices);
        self.execute_deferred_trigger_stmts(deferred, cancel)
    }
}
