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

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::SequenceDef;

use crate::Engine;

use super::identity::{key_of, oid_of};
use super::implicit_sequences;

/// A sequence a transaction restarted, and where it stood before.
#[derive(Debug, Clone)]
pub(crate) struct Restart {
    /// how many savepoints were open
    depth: usize,
    /// its OID in the committed catalog, which never changes; none for one
    /// the transaction made
    committed: Option<u32>,
    here: Here,
    /// the last value, and whether it was given out
    before: (i64, bool),
}

/// What the transaction and the statement know the sequence by.
#[derive(Debug, Clone)]
enum Here {
    Oid(u32),
    /// one without an OID
    Key(String),
    /// a rollback took it away
    Gone,
}

impl Restart {
    /// The OID of a sequence the transaction made, numbered again when the
    /// transaction takes in what others commit.
    pub(super) fn made(&self) -> Option<u32> {
        match self.here {
            Here::Oid(oid) if self.committed.is_none() => Some(oid),
            _ => None,
        }
    }

    pub(super) fn renumber(&mut self, now: Option<u32>) {
        self.here = now.map_or(Here::Gone, Here::Oid);
    }
}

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

    /// Where sequence `key` stands for the running statement, its own draws
    /// included: what a restart puts back when it is undone.
    pub(crate) fn sequence_position(&self, key: &str) -> Option<(i64, bool)> {
        crate::stmt_sequences::position(key, self.sequence_oid(key))
            .or_else(|| self.live_sequence(key).map(|d| (d.last_value, d.is_called)))
    }

    /// Put sequence `key`, which stood at `before`, back to `value`, so its
    /// next value is `value`, as part of the running transaction.
    fn restart_sequence(&mut self, key: &str, before: (i64, bool), value: i64) {
        // none: the running transaction made it and alone has it
        let shared = self.shared_sequence_key(key);
        let committed = (shared.as_ref()).and_then(|at| oid_of(&self.world.catalog, at));
        let here = (self.sequence_oid(key)).map_or_else(|| Here::Key(key.into()), Here::Oid);
        if let Some(st) = self.current_tx.and_then(|t| self.tx_catalogs.get_mut(&t)) {
            let depth = st.savepoints.len() + st.place_savepoints.len();
            st.sequence_undo.push(Restart {
                depth,
                committed,
                here,
                before,
            });
        }
        if let Some(seq) = shared.and_then(|at| self.world.catalog.sequence_mut(&at)) {
            (seq.last_value, seq.is_called) = (value, false);
        }
        if let Some(seq) = self.active_catalog_mut().sequence_mut(key) {
            (seq.last_value, seq.is_called) = (value, false);
            crate::stmt_sequences::refresh(key, seq);
        }
    }

    /// `ALTER SEQUENCE … RESTART` put `name` back from `before`: that is the
    /// transaction's to keep or take back.
    pub(crate) fn keep_restart(&mut self, name: &str, before: Option<(i64, bool)>) {
        if let Some(before) = before
            && let Some(def) = self.active_catalog().sequence(name)
        {
            let last = def.last_value;
            self.restart_sequence(name, before, last);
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
            if let Some(before) = self.sequence_position(&key) {
                self.restart_sequence(&key, before, start);
            }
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
            st.sequence_undo.drain(..).partition(|r| r.depth >= from);
        st.sequence_undo = kept;
        for r in undone.iter().rev() {
            self.put_restart_back(tx, r);
        }
    }

    /// Take back the restarts since the transaction had made `n` of them.
    pub(crate) fn undo_restarts_since(&mut self, tx: crate::TxId, n: usize) {
        let Some(st) = self.tx_catalogs.get_mut(&tx) else {
            return;
        };
        let undone = st.sequence_undo.split_off(n.min(st.sequence_undo.len()));
        for r in undone.iter().rev() {
            self.put_restart_back(tx, r);
        }
    }

    /// The sequence stands where it stood before `r`, in each place that has
    /// it: the transaction's copy, the committed catalog and what the running
    /// statement holds, which it writes out as it ends.
    fn put_restart_back(&mut self, tx: crate::TxId, r: &Restart) {
        let mut stands = None;
        let mut put = |seq: Option<&mut SequenceDef>| {
            if let Some(seq) = seq {
                (seq.last_value, seq.is_called) = r.before;
                stands = Some(seq.clone());
            }
        };
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            let cat = &mut st.copy.catalog;
            let key = match &r.here {
                Here::Oid(oid) => key_of(cat, *oid).map(String::from),
                Here::Key(key) => Some(key.clone()),
                Here::Gone => None,
            };
            put(key.and_then(|k| cat.sequence_mut(&k)));
        }
        let at = r.committed.and_then(|oid| key_of(&self.world.catalog, oid));
        if let Some(at) = at.map(String::from) {
            put(self.world.catalog.sequence_mut(&at));
        }
        if let Some(def) = stands {
            match &r.here {
                Here::Oid(oid) => crate::stmt_sequences::refresh_oid(*oid, &def),
                Here::Key(key) => crate::stmt_sequences::refresh(key, &def),
                Here::Gone => {}
            }
        }
    }

    /// After a RELEASE: what was restarted inside the released savepoints
    /// now belongs to the one enclosing them.
    pub(crate) fn settle_sequence_restarts(&mut self, tx: crate::TxId) {
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            let depth = st.savepoints.len() + st.place_savepoints.len();
            for r in &mut st.sequence_undo {
                r.depth = r.depth.min(depth);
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
