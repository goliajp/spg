//! The isolation level set in a transaction that is already open.

use crate::{Engine, EngineError};

impl Engine {
    /// The level was set in the open transaction, before its first query
    /// (PostgreSQL refuses it later): a frozen level takes its snapshot now,
    /// a later one when it is set again, and the others take one per
    /// statement.
    pub(crate) fn level_set_in_tx(&mut self) -> Result<(), EngineError> {
        use spg_sql::ast::IsolationLevel as L;
        let Some(tx) = self.current_tx else {
            return Ok(());
        };
        let Some(st) = self.tx_catalogs.get_mut(&tx) else {
            return Ok(());
        };
        st.cached_snapshot = None;
        // a copy made at BEGIN takes what committed before the snapshot
        self.maybe_rc_rebase(false)?;
        let commit_seq = self.shared.commits.lock().seq;
        // the snapshot it held is gone
        self.release_floor(tx);
        let snapshot = match self.sess().current_isolation_level {
            L::RepeatableRead | L::Serializable => Some(self.kept_snapshot(tx)),
            L::ReadUncommitted | L::ReadCommitted => None,
        };
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            // what committed before this snapshot is no conflict
            st.begin_commit_seq = commit_seq;
            st.holds_floor = snapshot.is_some();
            st.cached_snapshot = snapshot;
        }
        Ok(())
    }
}
