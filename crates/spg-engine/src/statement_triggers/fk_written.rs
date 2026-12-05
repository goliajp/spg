//! The tables a statement's foreign-key actions write, whose statement
//! triggers fire around it as PostgreSQL 18.6 fires them.

use alloc::string::String;
use alloc::vec::Vec;

use crate::Engine;
use crate::constraints::partition_fks::{referenced_columns, referenced_tables};

impl Engine {
    /// Note the tables an UPDATE of `table` writes through its referencing keys'
    /// ON UPDATE actions: those whose referenced key `plan` moved, rows of the
    /// old key or none, as PostgreSQL 18.6 fires their statement triggers.
    pub(crate) fn note_fk_update_children(
        &mut self,
        table: &str,
        plan: &[(
            usize,
            Vec<spg_storage::Value<'static>>,
            Vec<spg_storage::Value<'static>>,
        )],
    ) {
        use spg_storage::{FkAction, Value};
        let cat = self.active_catalog();
        let Some(key) = cat.get(table).map(|t| t.schema().name.clone()) else {
            return;
        };
        let targets = referenced_tables(cat, &key);
        let mut found: Vec<String> = Vec::new();
        for t in cat.iter_tables() {
            for fk in t.schema().foreign_keys.iter().filter(|fk| {
                self.fires_now(fk.ri_enabled[3])
                    && matches!(
                        fk.on_update,
                        FkAction::Cascade | FkAction::SetNull | FkAction::SetDefault
                    )
            }) {
                let Some(columns) = referenced_columns(cat, &targets, fk) else {
                    continue;
                };
                let moved = plan.iter().any(|(_, old, new)| {
                    let cols = || columns.iter();
                    cols().any(|&p| old.get(p) != new.get(p))
                        && cols().all(|&p| !matches!(old.get(p), Some(Value::Null) | None))
                });
                if moved && !found.contains(&t.schema().name) {
                    found.push(t.schema().name.clone());
                }
            }
        }
        self.note_fk_written(found.into_iter().map(|child| (child, "UPDATE")));
    }

    /// Note what a DELETE's cascade writes below a table it deleted rows of:
    /// that table's own children, as the statement's are.
    pub(crate) fn note_fk_cascaded(&mut self, steps: &[crate::constraints::FkChildStep]) {
        let below: Vec<(String, &'static str)> = (steps.iter())
            .filter_map(|s| s.deletes())
            .flat_map(|(t, _)| self.written_children(t, &["DELETE"]))
            .collect();
        self.note_fk_written(below);
    }

    /// What the children a statement on `table` wrote run before the
    /// statement's own AFTER row triggers, as PostgreSQL 18.6 runs it: their
    /// BEFORE statement triggers, then what their BEFORE row triggers ran.
    /// `events` are the statement's, when it removed any row.
    pub(crate) fn fire_fk_before(
        &mut self,
        table: &str,
        events: &[&str],
        cancel: crate::CancelToken<'_>,
    ) -> Result<(), crate::EngineError> {
        let mut children = self.written_children(table, events);
        for entry in self.sess().fk_written.children.clone() {
            if !children.contains(&entry) {
                children.push(entry);
            }
        }
        for entry in children {
            if self.sess().fk_written.before_fired.contains(&entry) {
                continue;
            }
            self.fire_statement_triggers(&entry.0, &[entry.1], "BEFORE", cancel)?;
            self.sess_mut().fk_written.before_fired.push(entry);
        }
        let w = &mut self.sess_mut().fk_written;
        let (ran, notices) = (
            core::mem::take(&mut w.row_before),
            core::mem::take(&mut w.notices),
        );
        self.queue_raised(notices);
        self.execute_deferred_trigger_stmts(ran, cancel)
    }

    pub(super) fn note_fk_written(
        &mut self,
        entries: impl IntoIterator<Item = (String, &'static str)>,
    ) {
        let noted = &mut self.sess_mut().fk_written.children;
        for entry in entries {
            if !noted.contains(&entry) {
                noted.push(entry);
            }
        }
    }

    /// The tables a DELETE of `table` writes through its referencing keys'
    /// ON DELETE actions, with what each does.
    pub(super) fn written_children(
        &self,
        table: &str,
        events: &[&str],
    ) -> Vec<(String, &'static str)> {
        use spg_storage::FkAction;
        let cat = self.active_catalog();
        let Some(key) = cat.get(table).map(|t| t.schema().name.clone()) else {
            return Vec::new();
        };
        if !events.contains(&"DELETE") {
            return Vec::new();
        }
        let targets = referenced_tables(cat, &key);
        let mut out: Vec<(String, &'static str)> = Vec::new();
        for t in cat.iter_tables() {
            for fk in t.schema().foreign_keys.iter().filter(|fk| {
                targets.contains(&fk.parent_table.as_str()) && self.fires_now(fk.ri_enabled[2])
            }) {
                let written = match fk.on_delete {
                    FkAction::Cascade => "DELETE",
                    FkAction::SetNull | FkAction::SetDefault => "UPDATE",
                    _ => continue,
                };
                let entry = (t.schema().name.clone(), written);
                if !out.contains(&entry) {
                    out.push(entry);
                }
            }
        }
        out
    }
}
