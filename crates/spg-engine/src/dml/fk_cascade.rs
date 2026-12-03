//! The ON UPDATE actions an UPDATE's moved keys take, level by level: a key a
//! cascade moves in a child is referenced in turn, as PostgreSQL 18.6 follows
//! it down to the grandchildren.

use alloc::string::ToString;
use alloc::vec::Vec;

use spg_storage::Value;

use super::child_rows::Moved;
use crate::constraints::{ChildPlan, plan_fk_parent_deletions, plan_fk_parent_updates};
use crate::{Engine, EngineError};

type Plan = [(usize, Vec<Value<'static>>, Vec<Value<'static>>)];

impl Engine {
    /// Take the ON UPDATE action of every key referencing `table` that `plan`
    /// moved, then the actions of the keys those moved, until none moves.
    /// `moved` learns where the rows they rewrote stand.
    pub(super) fn cascade_fk_updates(
        &mut self,
        table: &str,
        plan: &Plan,
        moved: &mut Moved,
    ) -> Result<(), EngineError> {
        self.note_unfired_actions(table, 3, &|fk| {
            let moved = |c: &usize| plan.iter().any(|(_, old, new)| old.get(*c) != new.get(*c));
            fk.parent_columns.iter().any(moved)
        });
        self.note_fk_update_children(table, plan);
        let steps = match plan_fk_parent_updates(
            self.active_catalog(),
            table,
            plan,
            &self.check_snapshot(),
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
                self.cascade_fk_updates(step.child_table(), &rewritten, moved)?;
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
        moved: &mut Moved,
    ) -> Result<(), EngineError> {
        self.note_unfired_actions(table, 2, &|_| !rows.is_empty());
        let steps = match plan_fk_parent_deletions(
            self.active_catalog(),
            table,
            &[],
            rows,
            &self.check_snapshot(),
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
            self.cascade_fk_deletes(&child, &removed, moved)?;
        }
        Ok(())
    }
}
