//! A set operation's arm after the first.

use spg_sql::ast::SelectStatement;

use crate::{CancelToken, Engine, EngineError, QueryResult};

impl Engine {
    /// The arm read as the first is: a partitioned table it reads as its
    /// partitions, the system columns of what it joins. One with arms of
    /// its own is a nested INTERSECT.
    pub(super) fn exec_arm(
        &self,
        arm: &SelectStatement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        // its FROM items' names, which may name another item than the head's
        crate::row_typeof::note_from(arm);
        if !arm.unions.is_empty() {
            return self.exec_select_cancel(arm, cancel);
        }
        // 9.1.0 ran the arm as written
        if crate::replay_mode::older_release() {
            return self.exec_bare_select_cancel(arm, cancel);
        }
        let expanded = match self.expand_partition_parents_in_select(arm)? {
            Some(arm) => Some(arm),
            None => self.expand_system_columns_in_joins(arm)?,
        };
        match expanded {
            Some(arm) => self.exec_select_cancel(&arm, cancel),
            None => self.exec_bare_select_cancel(arm, cancel),
        }
    }
}
