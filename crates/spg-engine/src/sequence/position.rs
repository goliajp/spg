//! Where a sequence stands, and which moves of it belong to a
//! transaction.
//!
//! A position lives in the committed catalog, and moving it forward —
//! `nextval`, a serial column numbering a row — is not undone by anything:
//! PostgreSQL never hands a value out twice. Moving it back —
//! `ALTER SEQUENCE … RESTART`, `TRUNCATE … RESTART IDENTITY` — is part of
//! the transaction: it stands at COMMIT and is taken back at ROLLBACK
//! (whole, or to a savepoint before it).
//!
//! A transaction works on a copy of the catalog and COMMIT puts back the
//! committed positions over the copy's, so a move written only to the
//! copy was lost: the next row after `BEGIN; ALTER TABLE …; INSERT …;
//! COMMIT` took the number that INSERT had just used.

use alloc::vec::Vec;

use crate::Engine;

use super::implicit_sequences;

impl Engine {
    /// Sequence `key` as this statement sees it, standing where it stands
    /// now: a transaction's copy of it can be behind the numbers other
    /// connections have taken since.
    pub(crate) fn live_sequence(&self, key: &str) -> Option<spg_storage::SequenceDef> {
        let mut def = self.active_catalog().sequence(key)?.clone();
        if !self.writes_committed()
            && let Some(at) = self.shared_sequence_key(key)
            && let Some(w) = self.world.catalog.sequence(&at)
        {
            def.last_value = w.last_value;
            def.is_called = w.is_called;
        }
        Some(def)
    }

    /// A counter column handed out `last` from sequence `key`. Only ever
    /// forward: another connection may have taken it further meanwhile.
    pub(crate) fn advance_sequence(&mut self, key: &str, last: i64) {
        let ahead = |seq: &spg_storage::SequenceDef| {
            let further = if seq.increment > 0 {
                last > seq.last_value
            } else {
                last < seq.last_value
            };
            !seq.is_called || further
        };
        let mut moved = false;
        let committed = self.writes_committed();
        if !committed
            && let Some(at) = self.shared_sequence_key(key)
            && let Some(seq) = self.world.catalog.sequence_mut(&at)
            && ahead(seq)
        {
            seq.last_value = last;
            seq.is_called = true;
            moved = true;
        }
        if let Some(seq) = self.active_catalog_mut().sequence_mut(key) {
            moved |= committed && ahead(seq);
            seq.last_value = last;
            seq.is_called = true;
            crate::stmt_sequences::refresh(key, seq);
        }
        self.counters_moved |= moved;
    }

    /// Undo an [`Self::advance_sequence`] of this statement: `key` stands at
    /// `last` again, called or not as it was.
    pub(crate) fn put_sequence_back(&mut self, key: &str, last: i64, called: bool) {
        if !self.writes_committed()
            && let Some(at) = self.shared_sequence_key(key)
            && let Some(seq) = self.world.catalog.sequence_mut(&at)
        {
            seq.last_value = last;
            seq.is_called = called;
        }
        if let Some(seq) = self.active_catalog_mut().sequence_mut(key) {
            seq.last_value = last;
            seq.is_called = called;
            crate::stmt_sequences::refresh(key, seq);
        }
    }

    /// Whether a committed sequence moved forward since the last call: a
    /// host that logs statements and not the failed ones has to log where
    /// the sequences now stand ([`Self::committed_counters`]), or recovery
    /// hands the values the failed statement drew out again.
    pub fn take_counters_moved(&mut self) -> bool {
        core::mem::take(&mut self.counters_moved)
    }

    /// Where every committed sequence stands, as [`Self::raise_counters`] reads it.
    #[must_use]
    pub fn committed_counters(&self) -> Vec<u8> {
        self.world.catalog.counters_all()
    }

    /// Raise the committed sequences to [`Self::committed_counters`]' positions.
    ///
    /// # Errors
    /// `Storage` when the bytes do not decode.
    pub fn raise_counters(&mut self, bytes: &[u8]) -> Result<(), crate::EngineError> {
        Ok(self.world.catalog.raise_counters(bytes)?)
    }

    /// Put sequence `key` back to `value`, so its next value is `value`,
    /// as part of the running transaction.
    pub(crate) fn restart_sequence(&mut self, key: &str, value: i64) {
        // none: the running transaction made it and alone has it
        let shared = self.shared_sequence_key(key);
        if let Some(at) = &shared
            && let Some(w) = self.world.catalog.sequence(at)
        {
            let before = (w.last_value, w.is_called);
            if let Some(st) = self.current_tx.and_then(|t| self.tx_catalogs.get_mut(&t)) {
                let depth = st.savepoints.len() + st.place_savepoints.len();
                st.sequence_undo
                    .push((depth, at.clone().into_owned(), before.0, before.1));
            }
        }
        if let Some(seq) = shared.and_then(|at| self.world.catalog.sequence_mut(&at)) {
            seq.last_value = value;
            seq.is_called = false;
        }
        if let Some(seq) = self.active_catalog_mut().sequence_mut(key) {
            seq.last_value = value;
            seq.is_called = false;
            crate::stmt_sequences::refresh(key, seq);
        }
    }

    /// `ALTER SEQUENCE … RESTART` put `name` back: that is the transaction's
    /// to keep or take back.
    pub(crate) fn keep_restart(&mut self, name: &str, restarted: bool) {
        if restarted && let Some(def) = self.active_catalog().sequence(name) {
            let last = def.last_value;
            self.restart_sequence(name, last);
        }
    }

    /// `TRUNCATE … RESTART IDENTITY`: every sequence the emptied tables'
    /// columns own starts over from its START. It was parsed and dropped,
    /// so the next row went on numbering where the old ones stopped.
    pub(crate) fn restart_owned_sequences(&mut self, tables: &[alloc::string::String]) {
        let owned: Vec<(
            alloc::string::String,
            i64,
            (alloc::string::String, alloc::string::String),
        )> = self
            .active_catalog()
            .sequences_all()
            .iter()
            .filter_map(|(k, d)| {
                let by = d.owned_by.clone().filter(|(t, _)| tables.contains(t))?;
                Some((k.clone(), d.start, by))
            })
            .collect();
        for (key, start, (table, column)) in owned {
            self.restart_sequence(&key, start);
            // and the floor a column keeps under its counter goes with it
            if let Some(t) = self.active_catalog_mut().get_by_key_mut(&table)
                && let Some(pos) = t.schema().column_position(&column)
            {
                t.schema_mut().columns[pos].auto_restart = None;
            }
        }
    }

    /// Take back the restarts a ROLLBACK undoes: all of them, or after a
    /// ROLLBACK TO those made since the savepoint.
    pub(crate) fn undo_sequence_restarts(&mut self, tx: crate::TxId, whole: bool) {
        let Some(st) = self.tx_catalogs.get_mut(&tx) else {
            return;
        };
        let from = if whole {
            0
        } else {
            st.savepoints.len() + st.place_savepoints.len()
        };
        let (undone, kept): (Vec<_>, Vec<_>) =
            st.sequence_undo.drain(..).partition(|(d, ..)| *d >= from);
        st.sequence_undo = kept;
        for (_, key, last, called) in undone.into_iter().rev() {
            if let Some(seq) = self.world.catalog.sequence_mut(&key) {
                seq.last_value = last;
                seq.is_called = called;
            }
        }
    }

    /// After a RELEASE: what was restarted inside the released savepoints
    /// now belongs to the one enclosing them.
    pub(crate) fn settle_sequence_restarts(&mut self, tx: crate::TxId) {
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            let depth = st.savepoints.len() + st.place_savepoints.len();
            for (d, ..) in &mut st.sequence_undo {
                *d = (*d).min(depth);
            }
        }
    }

    pub(crate) fn sequence_written(&self, text: &str) -> alloc::string::String {
        super::names::sequence_written_in(self.active_catalog(), text)
    }

    pub(crate) fn ensure_implicit_sequence(&mut self, seq_name: &str) {
        let cat = self.active_catalog();
        if cat.sequences_all().contains_key(seq_name) || cat.has_sequence(seq_name) {
            return;
        }
        // an implicit sequence is named from its table's key, the database's included
        let want = self.active_catalog().stored_relation_key(seq_name);
        // another database's serial of the same name is listed too
        let implicit = implicit_sequences(self.active_catalog());
        let Some(def) = (implicit.iter().find(|d| d.name == want))
            .or_else(|| implicit.iter().find(|d| d.name == seq_name))
            .cloned()
        else {
            return;
        };
        let _ = self.active_catalog_mut().create_sequence(def, true);
    }

    /// Make the sequence of each `serial` column of the table `key` now, as
    /// PostgreSQL 18.6 does at CREATE TABLE: made at the first insert, a
    /// value a failed or rolled-back insert drew went back to the table's
    /// counter and was handed out again.
    pub(crate) fn make_serial_sequences(&mut self, key: &str) {
        let Some(t) = self.active_catalog().get_by_key(key) else {
            return;
        };
        let names: alloc::vec::Vec<alloc::string::String> = (t.schema().columns.iter())
            .filter(|c| c.auto_increment && c.default_text.is_none())
            .map(|c| alloc::format!("{key}_{}_seq", c.name))
            .collect();
        for name in names {
            self.ensure_implicit_sequence(&name);
        }
    }

    /// The key a statement addresses the sequence `name` by, a serial's made
    /// first; `name` itself when no sequence answers to it.
    pub(crate) fn addressed_sequence_key(&mut self, name: &str) -> alloc::string::String {
        self.ensure_implicit_sequence(name);
        let key = self.active_catalog().sequence_key(name);
        if self.active_catalog().has_sequence(&key) {
            key
        } else {
            alloc::string::String::from(name)
        }
    }
}
