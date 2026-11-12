//! The ON UPDATE actions an UPDATE's moved keys take, level by level: a key a
//! cascade moves in a child is referenced in turn, as PostgreSQL 18.6 follows
//! it down to the grandchildren.

use alloc::vec::Vec;

use spg_storage::Value;

use crate::constraints::{ChildPlan, plan_fk_parent_deletions, plan_fk_parent_updates};
use crate::{Engine, EngineError};

type Plan = [(usize, Vec<Value<'static>>, Vec<Value<'static>>)];

impl Engine {
    /// Take the ON UPDATE action of every key referencing `table` that `plan`
    /// moved, then the actions of the keys those moved, until none moves.
    pub(super) fn cascade_fk_updates(
        &mut self,
        table: &str,
        plan: &Plan,
    ) -> Result<(), EngineError> {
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
            let rewritten = self.apply_fk_step(step)?;
            if !rewritten.is_empty() {
                self.cascade_fk_updates(step.child_table(), &rewritten)?;
            }
        }
        Ok(())
    }

    /// Take the ON DELETE action of every key referencing the rows of `table`
    /// at `positions`, valued `rows`, before they go: a RESTRICT refuses, a
    /// CASCADE removes the children and theirs in turn. Answers the positions
    /// it removed from `table` itself, which move the rows after them.
    pub(super) fn cascade_fk_deletes(
        &mut self,
        table: &str,
        positions: &[usize],
        rows: &[Vec<Value<'static>>],
    ) -> Result<Vec<usize>, EngineError> {
        let steps = match plan_fk_parent_deletions(
            self.active_catalog(),
            table,
            positions,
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
        for step in &steps {
            self.apply_fk_step(step)?;
        }
        self.note_fk_cascaded(&steps);
        let key = self.table_key(table);
        let mut removed: Vec<usize> = (steps.iter())
            .filter_map(|s| s.deletes())
            .filter(|(t, _)| key.as_deref() == Some(*t))
            .flat_map(|(_, p)| p.iter().copied())
            .collect();
        removed.sort_unstable();
        removed.dedup();
        Ok(removed)
    }
}

/// Where the row at `pos` is once the rows at `removed` (sorted) are gone.
pub(super) fn moved_past(pos: usize, removed: &[usize]) -> usize {
    pos - removed.partition_point(|&r| r < pos)
}
