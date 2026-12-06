//! 9.2.0 (N4c) — an in-place transaction's COMMIT, next to readers.
//!
//! An in-place transaction's rows are already in the committed tables, so
//! its COMMIT installs nothing: it checks what can still refuse it
//! (deferred keys), captures the rows for the log, and ends the
//! transaction. None of that needs the database alone, and taking it alone
//! was the one write section left in a sentori ingest transaction — a
//! barrier every other connection's statements waited behind (83 µs a
//! read section on average at c=8).
//!
//! Ending the transaction has to wait for the log, though. Its versions
//! becoming committed and its row locks going is what lets a transaction
//! waiting on one of its rows go on; if that one committed and was logged
//! first, recovery would replay the two in the wrong order. So a host that
//! logs a COMMIT's rows asks for the split ([`crate::Engine::request_split_commit`]),
//! runs the COMMIT in a read section, where it stops once nothing can
//! refuse it, logs the rows, and then ends it
//! ([`crate::Engine::finish_prepared_commit`]) — all in that section.

use crate::{EngineError, QueryResult};

impl crate::Engine {
    /// Let the next statement, if it is an in-place transaction's COMMIT,
    /// run next to readers and stop before ending the transaction; the
    /// host then logs its rows and calls [`Self::finish_prepared_commit`].
    /// Autocommit writers leave dependencies for [`Self::finish_implicit_dependencies`].
    pub fn request_split_commit(&mut self) {
        self.split_commit_requested = true;
    }

    /// Whether the last statement was a COMMIT that stopped before ending
    /// its transaction.
    #[must_use]
    pub const fn commit_prepared(&self) -> bool {
        self.prepared_commit.is_some()
    }

    /// End the transaction a split COMMIT prepared, once its rows are in
    /// the log.
    ///
    /// # Errors
    /// `NoActiveTransaction` when no COMMIT is prepared.
    pub fn finish_prepared_commit(&mut self) -> Result<QueryResult, EngineError> {
        let tx = self
            .prepared_commit
            .take()
            .ok_or(EngineError::NoActiveTransaction)?;
        let saved = self.current_tx.replace(tx);
        let r = self.finish_commit(tx);
        // its large-object descriptors end with it, numbering from 0 again
        self.sess_mut().lo_descriptors.clear();
        self.sess_mut().lo_next_fd = 0;
        self.current_tx = saved;
        r
    }

    /// The log could not take a prepared COMMIT's rows: the transaction
    /// does not end committed. It stays open, failed, for the ROLLBACK
    /// that ends it (which runs alone, and takes its rows back).
    pub fn abandon_prepared_commit(&mut self) {
        if let Some(tx) = self.prepared_commit.take()
            && let Some(st) = self.tx_catalogs.get_mut(&tx)
        {
            st.aborted = true;
        }
    }

    /// May this COMMIT run next to readers: the host will finish it, and
    /// the transaction is in place, so it installs nothing.
    pub(crate) fn commit_runs_next_to_readers(&self) -> bool {
        self.commit_may_split && self.own_tx_in_place()
    }
}
