//! The ON UPDATE actions an UPDATE's moved keys take, level by level: a key a
//! cascade moves in a child is referenced in turn, as PostgreSQL 18.6 follows
//! it down to the grandchildren.

use alloc::string::ToString;
use alloc::vec::Vec;

use spg_storage::Value;

use super::child_rows::Moved;
use crate::bind_names::exact_name;
use crate::constraints::{
    ChildPlan, ParentKeyView, enforce_fk_inserts, plan_fk_parent_deletions, plan_fk_parent_updates,
};
use crate::{Engine, EngineError};

type Plan = [(usize, Vec<Value<'static>>, Vec<Value<'static>>)];

impl Engine {
    /// An UPDATE's foreign keys, once `plan_with_old`'s rows are checked: a
    /// changed key must exist in its parent (`self_fks`, the table's own
    /// keys), and each changed key another table references takes its ON
    /// UPDATE action.
    pub(super) fn update_fk_checks(
        &mut self,
        table_name: &str,
        self_fks: Vec<spg_storage::ForeignKeyConstraint>,
        plan_with_old: &Plan,
        keys: ParentKeyView,
        moved: &mut Moved,
    ) -> Result<(), EngineError> {
        // Stage 2a: a changed key must exist in its parent; checked after
        // CHECK, row security and uniqueness, once the row is in, as on PG
        let self_fks = self.firing_checks(table_name, self_fks, 1);
        if !self_fks.is_empty() {
            // 9.2.0 — each key checks only the rows whose key columns the
            // UPDATE changes, as PostgreSQL 18 does: a row that broke a key
            // added NOT VALID could not have any other column updated.
            let changed = |fk: &spg_storage::ForeignKeyConstraint| -> Vec<Vec<Value<'static>>> {
                (plan_with_old.iter())
                    .filter(|(_, old, new)| {
                        fk.local_columns.iter().any(|&c| old.get(c) != new.get(c))
                    })
                    .map(|(_, _, new)| new.clone())
                    .collect()
            };
            // a DEFERRED key is checked at COMMIT or SET CONSTRAINTS IMMEDIATE
            let now = self.immediate_fks(&self_fks);
            for fk in &self_fks {
                self.note_deferred_fk_rows(table_name, core::slice::from_ref(fk), &changed(fk));
            }
            for fk in &now {
                let changed = changed(fk);
                if changed.is_empty() {
                    continue;
                }
                let found = enforce_fk_inserts(
                    self.active_catalog(),
                    table_name,
                    core::slice::from_ref(fk),
                    &changed,
                    self.sess().speaks_mysql,
                    &self.check_snapshot(),
                )?;
                self.wait_for_versions(&found.waits.0)?;
                self.rely_on_fk_keys(found.relies_on)?;
            }
        }
        // Stage 2b: each changed key some other table references acts per its `on_update`
        self.cascade_fk_updates(table_name, plan_with_old, keys, moved)
    }

    /// Take the ON UPDATE action of every key referencing `table` that `plan`
    /// moved, then the actions of the keys those moved, until none moves.
    /// `moved` learns where the rows they rewrote stand.
    pub(super) fn cascade_fk_updates(
        &mut self,
        table: &str,
        plan: &Plan,
        keys: ParentKeyView,
        moved: &mut Moved,
    ) -> Result<(), EngineError> {
        self.note_unfired_actions(table, 3, &|columns| {
            let moved = |c: &usize| plan.iter().any(|(_, old, new)| old.get(*c) != new.get(*c));
            columns.iter().any(moved)
        });
        self.note_fk_update_children(table, plan);
        let steps = match plan_fk_parent_updates(
            self.active_catalog(),
            table,
            plan,
            (&self.check_snapshot(), keys),
            &|state| self.fires_now(state),
        )? {
            ChildPlan::Steps(steps, removes) => {
                self.remove_fk_keys(removes)?;
                steps
            }
            ChildPlan::Wait(w) => return Err(self.waiting_for(&w.0)),
        };
        for step in &steps {
            let (_, rewritten) = self.apply_fk_step(step, moved)?;
            if !rewritten.is_empty() {
                let child = exact_name(self.active_catalog(), step.child_table());
                self.cascade_fk_updates(&child, &rewritten, ParentKeyView::Planned, moved)?;
            }
        }
        Ok(())
    }

    /// Take the ON DELETE action of every key referencing `rows`, rows of
    /// `table` the statement removed: a RESTRICT refuses, a CASCADE removes
    /// the children, and then the keys referencing what it removed act, so a
    /// child row a BEFORE trigger kept keeps its own children.
    pub(super) fn cascade_fk_deletes(
        &mut self,
        table: &str,
        rows: &[Vec<Value<'static>>],
        keys: ParentKeyView,
        moved: &mut Moved,
    ) -> Result<(), EngineError> {
        self.note_unfired_actions(table, 2, &|_| !rows.is_empty());
        let steps = match plan_fk_parent_deletions(
            self.active_catalog(),
            table,
            &[],
            rows,
            (&self.check_snapshot(), keys),
            &|state| self.fires_now(state),
        )? {
            ChildPlan::Steps(steps, removes) => {
                self.remove_fk_keys(removes)?;
                steps
            }
            ChildPlan::Wait(w) => return Err(self.waiting_for(&w.0)),
        };
        // nulls and defaults come before the deletes in the plan
        let mut gone = Vec::new();
        for step in &steps {
            let (removed, _) = self.apply_fk_step(step, moved)?;
            if !removed.is_empty() {
                gone.push((step.child_table().to_string(), removed));
            }
        }
        self.note_fk_cascaded(&steps);
        for (child, removed) in gone {
            let child = exact_name(self.active_catalog(), &child);
            self.cascade_fk_deletes(&child, &removed, ParentKeyView::Planned, moved)?;
        }
        Ok(())
    }
}
