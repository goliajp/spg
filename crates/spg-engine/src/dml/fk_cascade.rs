//! The ON UPDATE actions an UPDATE's moved keys take, level by level: a key a
//! cascade moves in a child is referenced in turn, as PostgreSQL 18.6 follows
//! it down to the grandchildren.

use alloc::vec::Vec;

use spg_storage::Value;

use crate::constraints::{ChildPlan, apply_fk_child_step, plan_fk_parent_updates};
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
            let rewritten = apply_fk_child_step(self.active_catalog_mut(), step)?;
            if !rewritten.is_empty() {
                self.cascade_fk_updates(step.child_table(), &rewritten)?;
            }
        }
        Ok(())
    }
}
