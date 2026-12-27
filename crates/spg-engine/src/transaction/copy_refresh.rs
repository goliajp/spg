//! READ COMMITTED for a transaction that works on a copy of the database.
//!
//! After its first DDL a transaction works on a copy, and the copy was
//! never brought up to date: its statements did not see rows others
//! committed after the copy was taken (PostgreSQL's READ COMMITTED does),
//! and a key another transaction had committed was refused only at
//! COMMIT, as a serialization failure, where PostgreSQL refuses the
//! INSERT itself with a unique violation.

use alloc::string::String;
use alloc::sync::Arc;

use crate::{Engine, EngineError, TxState};

impl Engine {
    /// Before COMMIT installs a transaction's copy: what others committed
    /// meanwhile joins it. A frozen snapshot's copy takes the tables it has
    /// not written too, which its foreign keys are checked against.
    pub(crate) fn bring_copy_to_commit(&mut self) -> Result<(), EngineError> {
        if self.keeps_one_snapshot()
            && (self.current_tx.and_then(|tx| self.tx_catalogs.get(&tx)))
                .is_some_and(|st| st.rebase_poisoned && !st.in_place)
        {
            self.refresh_copy()?;
            // open writers of rows change the tables without advancing the
            // commit epoch: the fold below finds what they stamped
        }
        self.fold_committed_rows_into_copy(None)
    }

    /// A table that a COMMIT is about to install over rows its copy never
    /// took in; there is none after [`Self::bring_copy_to_commit`]. A table
    /// the copy wrote was made again from the committed one, is still based
    /// on it, is locked against every writer, or is on one side alone.
    ///
    /// Not looked at: a table whose definition the copy changed under a lock
    /// that admits writers of rows, a measurement or a constraint validated.
    pub(super) fn installed_over_unseen_rows(&self, st: &TxState) -> Option<String> {
        let unseen = |key: &&String| {
            let (Some(mine), Some(now)) = (
                st.copy.catalog.get_by_key(key),
                self.world.catalog.table_arc_by_key(key),
            ) else {
                return false;
            };
            let Some(base) = st.copy.aligned.table_arc_by_key(key) else {
                return true;
            };
            !Arc::ptr_eq(&base, &now)
                && !st.copy.exclusive_tables.contains(*key)
                && core::ptr::eq(mine.schema(), base.schema())
        };
        st.copy.catalog.dirty_tables().iter().find(unseen).cloned()
    }

    /// Before a statement, when others have committed since: every table
    /// the transaction has not touched becomes the committed one, and every
    /// table it has only written rows to becomes the committed one with its
    /// rows again. Tables it locked exclusively are its own.
    pub(crate) fn refresh_copy(&mut self) -> Result<(), EngineError> {
        let Some(tx) = self.current_tx else {
            return Ok(());
        };
        let epoch = self.world.commit_epoch;
        let Some(st) = self.tx_catalogs.get_mut(&tx) else {
            return Ok(());
        };
        if st.copy.rebased_at_epoch == epoch {
            return Ok(());
        }
        // the registries first, as COMMIT merges them: another's new objects
        // keep their numbers and this transaction's move after them, so no
        // two relations in its view share an OID
        let made = self.sequences_made_in(tx);
        let cursors = !self.sess().cursors.is_empty();
        let Some(st) = self.tx_catalogs.get_mut(&tx) else {
            return Ok(());
        };
        let left = cursors.then(|| st.copy.catalog.clone());
        st.copy
            .catalog
            .merge_registries_from(&self.world.catalog, &st.copy.aligned);
        st.copy
            .catalog
            .merge_nontable_objects_from(&self.world.catalog);
        self.renumber_made_in(tx, made);
        if let Some(left) = left {
            self.renumber_cursor_tables(tx, &left);
        }
        let Some(st) = self.tx_catalogs.get_mut(&tx) else {
            return Ok(());
        };
        for key in self.world.catalog.table_names() {
            if st.copy.catalog.dirty_tables().contains(&key)
                || st.copy.exclusive_tables.contains(&key)
            {
                continue;
            }
            st.copy.catalog.adopt_table_from(&self.world.catalog, &key);
        }
        // and one another transaction dropped is gone
        for key in st.copy.catalog.table_names() {
            let untouched = !st.copy.catalog.dirty_tables().contains(&key)
                && !st.copy.exclusive_tables.contains(&key);
            if untouched
                && st.copy.aligned.get_by_key(&key).is_some()
                && self.world.catalog.get_by_key(&key).is_none()
            {
                st.copy.catalog.remove_table_unchanged(&key);
            }
        }
        self.fold_committed_rows_into_copy(None)?;
        let aligned = Arc::new(self.world.catalog.clone());
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            st.copy.aligned = aligned;
            st.copy.rebased_at_epoch = epoch;
        }
        Ok(())
    }
}
