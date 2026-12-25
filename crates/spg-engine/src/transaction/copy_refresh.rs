//! READ COMMITTED for a transaction that works on a copy of the database.
//!
//! After its first DDL a transaction works on a copy, and the copy was
//! never brought up to date: its statements did not see rows others
//! committed after the copy was taken (PostgreSQL's READ COMMITTED does),
//! and a key another transaction had committed was refused only at
//! COMMIT, as a serialization failure, where PostgreSQL refuses the
//! INSERT itself with a unique violation.

use alloc::vec::Vec;

use crate::{Engine, EngineError};

impl Engine {
    /// Before COMMIT installs a transaction's copy: what others committed
    /// meanwhile joins it. A frozen snapshot's copy takes the tables it has
    /// not written too, which its foreign keys are checked against.
    pub(crate) fn bring_copy_to_commit(&mut self) -> Result<(), EngineError> {
        if self.keeps_one_snapshot()
            && let Some(st) = self.current_tx.and_then(|tx| self.tx_catalogs.get(&tx))
            && st.rebase_poisoned
            && !st.in_place
        {
            let metadata_tables: Vec<_> = st
                .table_metadata
                .keys()
                .filter(|key| !st.exclusive_tables.contains(*key))
                .cloned()
                .collect();
            self.refresh_copy()?;
            // open row writers can change these tables without advancing the commit epoch
            return self.fold_committed_rows_into_copy(Some(&metadata_tables));
        }
        self.fold_committed_rows_into_copy(None)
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
        if st.rebased_at_epoch == epoch {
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
        let left = cursors.then(|| st.catalog.clone());
        st.catalog
            .merge_registries_from(&self.world.catalog, &st.aligned);
        st.catalog.merge_nontable_objects_from(&self.world.catalog);
        self.renumber_made_in(tx, made);
        if let Some(left) = left {
            self.renumber_cursor_tables(tx, &left);
        }
        let Some(st) = self.tx_catalogs.get_mut(&tx) else {
            return Ok(());
        };
        for key in self.world.catalog.table_names() {
            if st.catalog.dirty_tables().contains(&key) || st.exclusive_tables.contains(&key) {
                continue;
            }
            st.catalog.adopt_table_from(&self.world.catalog, &key);
        }
        // and one another transaction dropped is gone
        for key in st.catalog.table_names() {
            let untouched =
                !st.catalog.dirty_tables().contains(&key) && !st.exclusive_tables.contains(&key);
            if untouched
                && st.aligned.get_by_key(&key).is_some()
                && self.world.catalog.get_by_key(&key).is_none()
            {
                st.catalog.remove_table_unchanged(&key);
            }
        }
        self.fold_committed_rows_into_copy(None)?;
        let aligned = self.world.catalog.clone();
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            st.aligned = aligned;
            st.rebased_at_epoch = epoch;
        }
        Ok(())
    }
}
