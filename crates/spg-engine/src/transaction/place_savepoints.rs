//! Savepoints a transaction made while it wrote in place.
//!
//! Such a savepoint is the writer version its later writes carry, not a
//! copy of the catalog. The transaction keeps it when a statement moves
//! it onto a copy of the database (see `leave_in_place`); it was lost
//! there, and `SAVEPOINT s; TRUNCATE t; ROLLBACK TO s` failed with
//! "savepoint not found" and aborted the transaction.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Engine, TxId};

impl Engine {
    /// ROLLBACK TO the in-place savepoint `name`, if the transaction has
    /// one: its version and every later one are taken back from the
    /// committed tables, and a copy the transaction moved onto since is
    /// thrown away — everything on it came after the savepoint.
    pub(super) fn rollback_to_place_savepoint(&mut self, tx: TxId, name: &str) -> bool {
        let Some(pos) = self
            .tx_catalogs
            .get(&tx)
            .and_then(|s| s.place_savepoints.iter().rposition(|(n, _)| n == name))
        else {
            return false;
        };
        let gone: Vec<u64> = self
            .tx_catalogs
            .get_mut(&tx)
            .map(|s| {
                s.place_savepoints
                    .split_off(pos)
                    .into_iter()
                    .map(|(_, v)| v)
                    .collect()
            })
            .unwrap_or_default();
        for &v in &gone {
            self.undo_version_in_world(v);
            self.abort_writer_version(v);
            self.release_tx_locks(v);
        }
        let fresh = self.begin_writer_version();
        // before the copy is taken, so it holds the positions put back
        self.undo_sequence_restarts(tx, false);
        let copy = (!self.tx_catalogs.get(&tx).is_some_and(|s| s.in_place)).then(|| {
            let mut c = self.world.catalog.clone();
            c.clear_dirty_tables();
            c
        });
        let aligned = self.world.catalog.clone();
        let epoch = self.world.commit_epoch;
        let mut settled = None;
        if let Some(s) = self.tx_catalogs.get_mut(&tx) {
            s.place_savepoints.push((String::from(name), fresh));
            if let Some(copy) = copy {
                s.catalog = copy;
                settled = Some(core::mem::replace(&mut s.aligned, aligned));
                s.rebased_at_epoch = epoch;
                s.savepoints.clear();
                s.exclusive_tables.clear();
                s.table_metadata.clear();
            }
        }
        if settled.is_some() {
            self.forget_vanished_cursor_tables(settled.as_ref());
        }
        if let Some(g) = self.tx_gucs.get_mut(&tx)
            && let Some(p) = g.savepoints.iter().rposition(|(n, ..)| n == name)
        {
            g.savepoints.truncate(p + 1);
            let (_, settings, kept) = g.savepoints[p].clone();
            g.kept = kept;
            self.install_settings(&settings);
        }
        true
    }

    /// RELEASE the in-place savepoint `name`, if the transaction has one:
    /// it and those nested in it lose their names; their versions stay
    /// the transaction's, and commit with it.
    pub(super) fn release_place_savepoint(&mut self, tx: TxId, name: &str) -> bool {
        let Some(st) = self.tx_catalogs.get_mut(&tx) else {
            return false;
        };
        let Some(pos) = st.place_savepoints.iter().rposition(|(n, _)| n == name) else {
            return false;
        };
        for (n, _) in &mut st.place_savepoints[pos..] {
            n.clear();
        }
        // every savepoint on a copy came after this one
        st.savepoints.clear();
        if let Some(g) = self.tx_gucs.get_mut(&tx)
            && let Some(p) = g.savepoints.iter().rposition(|(n, ..)| n == name)
        {
            g.savepoints.truncate(p);
        }
        self.settle_sequence_restarts(tx);
        true
    }

    /// Whether a ROLLBACK TO in this connection's transaction may write the
    /// committed tables: versions it wrote in place, sequences it restarted.
    pub(crate) fn taking_back_writes_the_world(&self) -> bool {
        self.own_open_tx()
            .and_then(|t| self.tx_catalogs.get(&t))
            .is_some_and(|s| !s.place_savepoints.is_empty() || !s.sequence_undo.is_empty())
    }
}

impl crate::TxState {
    /// Whether a savepoint is open: on the transaction's copy, or one made
    /// while it wrote in place (a statement's own unnamed mark is not one).
    pub(crate) fn in_subtransaction(&self) -> bool {
        !self.savepoints.is_empty() || self.place_savepoints.iter().any(|(n, _)| !n.is_empty())
    }
}
