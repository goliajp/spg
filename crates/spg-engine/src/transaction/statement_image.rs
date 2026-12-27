//! What a transaction on a copy of the database goes back to: the start of
//! a statement that failed (MySQL) or has to wait and run again, or a
//! savepoint.

use spg_sql::ast::Statement;
use spg_storage::Catalog;

use super::{TxStmtClass, classify_stmt_for_tx};
use crate::cursor::CursorNumbers;
use crate::section_safety::SectionFacts;
use crate::users::UserStore;
use crate::{Engine, EngineError, TxState};

#[derive(Debug, Clone)]
pub(crate) struct StatementImage {
    catalog: Catalog,
    /// the role shadow, which subtransactions roll back too
    users: Option<UserStore>,
    exclusive_tables: alloc::collections::BTreeSet<alloc::string::String>,
    table_metadata: crate::ddl::column_statistics::TableMetadataChanges,
    /// what `catalog` had of others' commits: COMMIT looks for the later ones
    pub(crate) aligned: Catalog,
    /// the cursors open then
    cursors: CursorNumbers,
}

impl TxState {
    pub(crate) fn image(&self, cursors: CursorNumbers) -> StatementImage {
        StatementImage {
            catalog: self.catalog.clone(),
            users: self.users.clone(),
            exclusive_tables: self.exclusive_tables.clone(),
            table_metadata: self.table_metadata.clone(),
            aligned: self.aligned.clone(),
            cursors,
        }
    }
}

impl Engine {
    /// The image of a statement that may have to be undone alone. MySQL
    /// undoes a failed statement and keeps the transaction, where
    /// PostgreSQL's whole block is aborted; on both, a statement that writes
    /// and then finds it must wait starts over. Taken once the copy has what
    /// others committed, as it is when the statement runs again.
    pub(crate) fn statement_image(
        &self,
        stmt: &Statement,
        facts: Option<&SectionFacts>,
    ) -> Option<StatementImage> {
        let undone = self.sess().speaks_mysql
            && !matches!(classify_stmt_for_tx(stmt), TxStmtClass::TxControl);
        if !undone && !facts.is_some_and(|f| self.may_stop_halfway(f)) {
            return None;
        }
        let state = self.tx_catalogs.get(&self.own_open_tx()?)?;
        Some(state.image(self.cursor_numbers()))
    }

    /// Put the open transaction back where `image` found it, and force the
    /// next statement's rebase.
    pub(crate) fn restore_statement_image(&mut self, image: StatementImage) {
        let before = self.world.commit_epoch.wrapping_sub(1);
        if let Some(state) = self.current_tx.and_then(|tx| self.tx_catalogs.get_mut(&tx)) {
            let settled = (!state.aligned.same_oids(&image.aligned)).then(|| image.aligned.clone());
            state.catalog = image.catalog;
            state.users = image.users;
            state.exclusive_tables = image.exclusive_tables;
            state.table_metadata = image.table_metadata;
            state.aligned = image.aligned;
            state.rebased_at_epoch = before;
            self.put_cursor_numbers_back(&image.cursors, settled.as_ref());
        }
    }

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
