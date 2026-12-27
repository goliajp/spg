//! A sequence is the object its OID names: `ALTER SEQUENCE … RENAME TO`
//! changes neither where it stands nor what `currval` answers, as on
//! PostgreSQL. A session keeps what it was handed by OID; a position is
//! kept by name, so where a transaction may have renamed the sequence the
//! look-up goes from the name to the OID and back.

use alloc::borrow::Cow;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColumnSchema, OidClass};

use crate::cursor::CursorNumbers;
use crate::sequence::position::Restart;
use crate::transaction::TxCopy;
use crate::{Engine, TxId};

pub(crate) fn oid_of(cat: &Catalog, key: &str) -> Option<u32> {
    cat.oid_of(OidClass::Sequence, key)
        .or_else(|| cat.oid_of(OidClass::Sequence, &cat.sequence_key(key)))
}

pub(super) fn key_of(cat: &Catalog, oid: u32) -> Option<&str> {
    cat.object_for_oid(OidClass::Sequence, oid)
}

/// The sequence an identity column of the table keyed `table` counts in,
/// whatever that is called: the one written down for it, else the one its
/// name implies, else one it owns (a release before 9.2 wrote none down).
pub(crate) fn identity_sequence_key(cat: &Catalog, table: &str, col: &ColumnSchema) -> String {
    let owns = |d: &spg_storage::SequenceDef| {
        (d.owned_by.as_ref()).is_some_and(|(t, c)| t == table && *c == col.name)
    };
    let owned = |key: &str| cat.sequences_all().get(key).is_some_and(owns);
    if let Some(key) = cat.renamed_identity_sequence(table, &col.name)
        && owned(key)
    {
        return String::from(key);
    }
    let implied = alloc::format!("{table}_{}_seq", col.name);
    if owned(&implied) {
        return implied;
    }
    (cat.sequences_all().iter())
        .find(|(_, d)| owns(d))
        .map_or(implied, |(k, _)| k.clone())
}

/// Where the sequences of `committed` stand, which a commit leaves as it is,
/// each under the key the transaction that began from `start` and is at
/// `mine` leaves it at; one it dropped is not listed.
pub(crate) fn counters_kept(
    committed: &Catalog,
    start: &Catalog,
    mine: &Catalog,
) -> Vec<(String, i64, bool)> {
    let mut counters = Vec::new();
    for (key, last, called) in committed.sequence_counters() {
        let at = match start.oid_of(OidClass::Sequence, &key) {
            Some(oid) if mine.oid_of(OidClass::Sequence, &key) != Some(oid) => {
                key_of(mine, oid).map(String::from)
            }
            _ => Some(key),
        };
        counters.extend(at.map(|k| (k, last, called)));
    }
    counters
}

impl Engine {
    /// The key the committed catalog keeps the sequence `key` names under;
    /// `None` when only the running transaction has it.
    pub(crate) fn shared_sequence_key<'k>(&self, key: &'k str) -> Option<Cow<'k, str>> {
        let at = self.key_before_transaction(key)?;
        self.world.catalog.has_sequence(&at).then_some(at)
    }

    /// The key the committed catalog has the sequence `key` names in the
    /// running transaction under: the transaction or another connection may
    /// have renamed it since. `None` for a sequence the transaction made
    /// under a name it had freed, and for one another connection dropped.
    fn key_before_transaction<'k>(&self, key: &'k str) -> Option<Cow<'k, str>> {
        let copy = (self.current_tx)
            .and_then(|t| self.tx_catalogs.get(&t))
            .filter(|st| !st.in_place)
            .filter(|st| {
                !st.copy.catalog.same_oids(&st.copy.aligned)
                    || !self.world.catalog.same_oids(&st.copy.aligned)
            });
        let Some(st) = copy else {
            return Some(Cow::Borrowed(key));
        };
        let here = st.copy.catalog.sequence_key(key);
        let Some(oid) = st.copy.catalog.oid_of(OidClass::Sequence, &here) else {
            return Some(Cow::Borrowed(key));
        };
        if key_of(&st.copy.aligned, oid).is_none() {
            // made by the transaction
            return match st.copy.aligned.oid_of(OidClass::Sequence, &here) {
                Some(_) => None,
                None => Some(Cow::Borrowed(key)),
            };
        }
        // an OID the committed catalog had is never handed to another object
        let now = key_of(&self.world.catalog, oid)?;
        if now == here {
            return Some(Cow::Borrowed(key));
        }
        Some(Cow::Owned(String::from(now)))
    }

    /// Does the running statement work on the committed catalog itself?
    pub(crate) fn writes_committed(&self) -> bool {
        (self.current_tx)
            .and_then(|t| self.tx_catalogs.get(&t))
            .is_none_or(|st| st.in_place)
    }

    /// The OID of sequence `key` here.
    pub(crate) fn sequence_oid(&self, key: &str) -> Option<u32> {
        oid_of(self.active_catalog(), key)
    }

    /// Sequence `key` handed this session `v`.
    pub(crate) fn note_drawn(&mut self, key: &str, v: i64) {
        if let Some(oid) = oid_of(self.active_catalog(), key) {
            let sess = self.sess_mut();
            sess.seq_currvals.insert(oid, v);
            sess.last_sequence_used = Some(oid);
        }
    }

    /// Sequence `key` is the one `lastval()` answers for.
    pub(crate) fn note_last_drawn(&mut self, key: &str) {
        self.sess_mut().last_sequence_used = oid_of(self.active_catalog(), key);
    }

    /// [`Self::note_drawn`], leaving what `lastval()` answers.
    pub(crate) fn note_currval(&mut self, key: &str, v: i64) {
        if let Some(oid) = oid_of(self.active_catalog(), key) {
            self.sess_mut().seq_currvals.insert(oid, v);
        }
    }

    /// What `currval` of sequence `key` answers this session.
    pub(crate) fn session_currval(&self, key: &str) -> Option<i64> {
        let oid = oid_of(self.active_catalog(), key)?;
        self.sess().seq_currvals.get(&oid).copied()
    }

    /// What `lastval()` answers this session.
    pub(crate) fn session_lastval(&self) -> Option<i64> {
        let last = self.sess().last_sequence_used?;
        self.sess().seq_currvals.get(&last).copied()
    }

    /// The sequences this session holds a value for, or the running
    /// transaction restarted, that the transaction made, with their keys. Their numbers are not settled
    /// until it commits: another connection's commit can take one, and this
    /// transaction's sequence is numbered again.
    pub(crate) fn sequences_made_in(&self, tx: TxId) -> Vec<(u32, String)> {
        let Some(st) = self.tx_catalogs.get(&tx) else {
            return Vec::new();
        };
        let held = self.sess().seq_currvals.keys().copied();
        let restarted = st.sequence_undo.iter().filter_map(Restart::made);
        (held.chain(restarted).collect::<BTreeSet<_>>().into_iter())
            .filter(|oid| key_of(&st.copy.aligned, *oid).is_none())
            .filter_map(|oid| Some((oid, String::from(key_of(&st.copy.catalog, oid)?))))
            .collect()
    }

    /// The copy of `tx` took in what others committed.
    pub(crate) fn renumber_made_in(&mut self, tx: TxId, made: Vec<(u32, String)>) {
        if let Some(st) = self.tx_catalogs.get(&tx) {
            let moved = (made.into_iter())
                .map(|(old, key)| (old, st.copy.catalog.oid_of(OidClass::Sequence, &key)))
                .collect();
            self.renumber_sequences(tx, moved);
        }
    }

    /// Each sequence that was `moved.0` is `moved.1` now, or gone.
    fn renumber_sequences(&mut self, tx: TxId, moved: Vec<(u32, Option<u32>)>) {
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            for r in &mut st.sequence_undo {
                let was = r.made();
                if let Some((_, now)) = moved.iter().find(|(old, _)| Some(*old) == was) {
                    r.renumber(*now);
                }
            }
        }
        let sess = self.sess_mut();
        let last = sess.last_sequence_used;
        let values: Vec<Option<i64>> = (moved.iter())
            .map(|(old, _)| sess.seq_currvals.remove(old))
            .collect();
        for ((old, now), v) in moved.into_iter().zip(values) {
            if let (Some(now), Some(v)) = (now, v) {
                sess.seq_currvals.insert(now, v);
            }
            if last == Some(old) {
                sess.last_sequence_used = now;
            }
        }
    }

    /// Put the copy of `tx` back to `copy`, with what the `cursors` open then
    /// held; the catalog given up for it. A sequence the
    /// transaction made is on the copy alone: where it stands does not go
    /// back, and its number does when the copy took in others' commits since.
    pub(crate) fn roll_back_to_copy(
        &mut self,
        tx: TxId,
        copy: TxCopy,
        cursors: &CursorNumbers,
    ) -> Option<Catalog> {
        let made = self.sequences_made_in(tx);
        let left = self.put_image_back(tx, copy, cursors)?;
        let st = self.tx_catalogs.get_mut(&tx)?;
        let numbered_alike = left.aligned.same_oids(&st.copy.aligned);
        let left = left.catalog;
        let mut drawn = Vec::new();
        let mut moved = Vec::new();
        for (old, key) in made {
            let now = if numbered_alike {
                key_of(&st.copy.catalog, old).map(|k| (old, String::from(k)))
            } else {
                oid_of(&st.copy.catalog, &key).map(|oid| (oid, key.clone()))
            };
            moved.push((old, now.as_ref().map(|(oid, _)| *oid)));
            let last = left.sequences_all().get(&key).filter(|d| d.is_called);
            drawn.extend(now.zip(last).map(|((_, k), d)| (k, d.last_value)));
        }
        st.copy.catalog.raise_sequences(&drawn);
        self.renumber_sequences(tx, moved);
        self.forget_vanished_sequences();
        Some(left)
    }

    /// After a rollback: a value held for a sequence that went with it must
    /// not answer for the next one to take its number.
    pub(crate) fn forget_vanished_sequences(&mut self) {
        let gone: Vec<u32> = (self.sess().seq_currvals.keys().copied())
            .filter(|oid| key_of(self.active_catalog(), *oid).is_none())
            .filter(|oid| key_of(&self.world.catalog, *oid).is_none())
            .collect();
        for oid in gone {
            self.sess_mut().seq_currvals.remove(&oid);
        }
    }

    /// Take the sequences forward from `discarded`, a catalog being thrown
    /// away that began as `start` (as the committed one, when `None`): no
    /// number is handed out twice.
    pub(crate) fn carry_counters(&mut self, discarded: &Catalog, start: Option<&Catalog>) {
        let kept = &self.world.catalog;
        let drawn = drawn_in(discarded, start.unwrap_or(kept), kept);
        self.world.catalog.carry_counters_from(discarded, &drawn);
    }

    /// Put `saved` back as the catalog a routine works on: a block's
    /// `EXCEPTION` undid what it did, but for the numbers it took.
    pub(crate) fn put_catalog_back(&mut self, saved: Catalog) {
        self.write_out_draws();
        let discarded = core::mem::replace(self.active_catalog_mut(), saved);
        self.forget_vanished_cursor_tables(None);
        self.carry_draws(&discarded);
    }

    /// The catalog a routine works on was put back and `discarded` is what
    /// it was: no number a sequence gave out there is given out again.
    pub(crate) fn carry_draws(&mut self, discarded: &Catalog) {
        if discarded.same_sequences(self.active_catalog()) {
            return;
        }
        let kept = self.active_catalog();
        let mut drawn = drawn_in(discarded, kept, kept);
        // one the block renamed or dropped is found by its OID
        drawn.extend(
            (crate::stmt_sequences::drawn_by_oid().into_iter())
                .filter_map(|(oid, v)| Some((String::from(key_of(kept, oid)?), v))),
        );
        self.active_catalog_mut().raise_sequences(&drawn);
        let kept = self.active_catalog();
        let other = |key: &str| oid_of(discarded, key) != oid_of(kept, key);
        crate::stmt_sequences::copy_again(other, kept);
        self.forget_vanished_sequences();
    }
}

/// Where `discarded`, which began as `start`, left the sequences `kept` has,
/// by key there. A sequence is the one of its OID, and one `discarded` made
/// is gone with it.
fn drawn_in(discarded: &Catalog, start: &Catalog, kept: &Catalog) -> Vec<(String, i64)> {
    (discarded.sequences_all().iter())
        .filter(|(_, d)| d.is_called)
        .filter_map(|(k, d)| {
            let oid = discarded.oid_of(OidClass::Sequence, k)?;
            key_of(start, oid)?;
            Some((String::from(key_of(kept, oid)?), d.last_value))
        })
        .collect()
}
