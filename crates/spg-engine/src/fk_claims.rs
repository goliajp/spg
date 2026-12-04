//! 9.2.0 — the referenced keys foreign-key checks are relying on.
//!
//! A child's check finds its parent there, and a parent's DELETE (or key
//! UPDATE) finds no child referencing it. Each is right when it looks; but
//! a child INSERT and a parent DELETE running at the same time each latch
//! only their own table, and each can look before the other's row is
//! published: both pass, and the child is left pointing at nothing.
//! PostgreSQL closes this with row locks taken as it checks (the child
//! locks the parent row FOR KEY SHARE, the deleter FOR UPDATE). SPG's row
//! locks name a row version, and an UPDATE that keeps the key moves the
//! row to a new version, so they cannot carry the child's claim; this
//! names the key instead.
//!
//! A child CLAIMS each parent key it relies on (shared), and a parent
//! DELETE or key UPDATE each key it removes (exclusive), in the step that
//! finds no conflicting claim; one that finds one waits for its holder,
//! and runs again when it ends. Registration and the conflict test are
//! one step under one lock, so of two writers racing on a key, the second
//! always sees the first. A claim lasts as long as the rows that rest on
//! it are not yet safely visible: to the end of the transaction, or — for
//! a statement outside one — until its section has published its rows
//! ([`crate::Engine::end_section`]).
//!
//! The key is the parent row's own values in the referenced columns, so
//! both sides name it the same way whatever the child's column types.

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Table, Value};

/// A referenced key: the parent table's stored name, the referenced
/// columns, and the parent row's values in them.
pub(crate) type RefKey = (String, Vec<usize>, String);

/// The key `values` (a parent row's) hold in `columns` of `parent`.
pub(crate) fn ref_key(parent: &Table, columns: &[usize], values: &[Value<'static>]) -> RefKey {
    let key: Vec<Value<'static>> = columns
        .iter()
        .map(|&c| values.get(c).cloned().unwrap_or(Value::Null))
        .collect();
    (
        parent.schema().name.clone(),
        columns.to_vec(),
        crate::aggregate::encode_key(&key),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// A child relies on the key.
    Share,
    /// A parent write removes it.
    Exclusive,
}

/// 9.2.0 — the claims of every writer on referenced keys.
#[derive(Debug, Default)]
pub(crate) struct FkClaims {
    held: hashbrown::HashMap<RefKey, Vec<(u64, Mode)>>,
    by_version: BTreeMap<u64, Vec<RefKey>>,
}

impl FkClaims {
    /// Claim `keys` for a child written under `v`, unless another writer
    /// is removing one of them: then those writers, and nothing claimed.
    /// The versions of `v`'s own transaction (`kin`) are no other writer.
    pub(crate) fn share(&mut self, v: u64, keys: Vec<RefKey>, kin: &[u64]) -> Vec<u64> {
        self.claim(v, keys, Mode::Share, kin)
    }

    /// Claim `keys` for a parent write under `v` that removes them, unless
    /// another writer relies on or removes one: then those writers.
    pub(crate) fn exclusive(&mut self, v: u64, keys: Vec<RefKey>, kin: &[u64]) -> Vec<u64> {
        self.claim(v, keys, Mode::Exclusive, kin)
    }

    fn claim(&mut self, v: u64, keys: Vec<RefKey>, mode: Mode, kin: &[u64]) -> Vec<u64> {
        let mut holders: Vec<u64> = Vec::new();
        for k in &keys {
            for &(w, m) in self.held.get(k).map_or(&[][..], Vec::as_slice) {
                let other = w != v && !kin.contains(&w);
                let conflicts = other && (mode == Mode::Exclusive || m == Mode::Exclusive);
                if conflicts && !holders.contains(&w) {
                    holders.push(w);
                }
            }
        }
        if !holders.is_empty() {
            return holders;
        }
        for k in keys {
            let entry = self.held.entry(k.clone()).or_default();
            if !entry.contains(&(v, mode)) {
                entry.push((v, mode));
                self.by_version.entry(v).or_default().push(k);
            }
        }
        holders
    }

    /// The claims of `from`, which ends inside `to`, are `to`'s.
    pub(crate) fn hand_over(&mut self, from: u64, to: u64) {
        let Some(keys) = self.by_version.remove(&from) else {
            return;
        };
        for k in keys {
            let Some(entry) = self.held.get_mut(&k) else {
                continue;
            };
            for (w, m) in core::mem::take(entry) {
                let w = if w == from { to } else { w };
                if !entry.contains(&(w, m)) {
                    entry.push((w, m));
                }
            }
            let mine = self.by_version.entry(to).or_default();
            if !mine.contains(&k) {
                mine.push(k);
            }
        }
    }

    /// Every claim of `v`.
    pub(crate) fn release(&mut self, v: u64) {
        let mine = self.by_version.remove(&v).unwrap_or_default();
        let freed = !mine.is_empty();
        for k in mine {
            if let Some(entry) = self.held.get_mut(&k) {
                entry.retain(|&(w, _)| w != v);
                if entry.is_empty() {
                    self.held.remove(&k);
                }
            }
        }
        crate::lock_waits::note_release_if(freed);
    }
}

impl crate::Engine {
    /// Claim the parent keys a child write relies on, or wait for a
    /// writer removing one of them.
    pub(crate) fn rely_on_fk_keys(&mut self, keys: Vec<RefKey>) -> Result<(), crate::EngineError> {
        if keys.is_empty() {
            return Ok(());
        }
        let v = self.statement_claim_version();
        let kin = self.lock_kin();
        let holders = self.shared.fk_claims.lock().share(v, keys, &kin);
        self.wait_for_versions(&holders)
    }

    /// Claim the referenced keys a parent write removes, or wait for a
    /// writer relying on or removing one of them.
    pub(crate) fn remove_fk_keys(&mut self, keys: Vec<RefKey>) -> Result<(), crate::EngineError> {
        if keys.is_empty() {
            return Ok(());
        }
        let v = self.statement_claim_version();
        let kin = self.lock_kin();
        let holders = self.shared.fk_claims.lock().exclusive(v, keys, &kin);
        self.wait_for_versions(&holders)
    }

    /// The version a claim is made under: the writer version of this
    /// statement, remembered when no transaction is open so the claim
    /// can end with the statement's section.
    fn statement_claim_version(&mut self) -> u64 {
        let v = self.writer_version_for_current_stmt();
        if self.own_open_tx().is_none() && !self.statement_fk_claims.contains(&v) {
            self.statement_fk_claims.push(v);
        }
        v
    }

    /// The claims of statements outside a transaction: their rows are
    /// published (their section has ended, or this handle runs its
    /// statements one at a time).
    pub(crate) fn release_statement_fk_claims(&mut self) {
        if self.statement_fk_claims.is_empty() {
            return;
        }
        let mut claims = self.shared.fk_claims.lock();
        for v in self.statement_fk_claims.drain(..) {
            claims.release(v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(n: &str) -> RefKey {
        (String::from("p"), alloc::vec![0], String::from(n))
    }

    #[test]
    fn children_share_a_key_and_a_remover_waits_for_them() {
        let mut c = FkClaims::default();
        assert_eq!(c.share(10, alloc::vec![k("1")], &[]).len(), 0);
        assert_eq!(c.share(11, alloc::vec![k("1")], &[]).len(), 0);
        assert_eq!(
            c.exclusive(20, alloc::vec![k("1")], &[]),
            alloc::vec![10, 11]
        );
        c.release(10);
        c.release(11);
        assert_eq!(c.exclusive(20, alloc::vec![k("1")], &[]).len(), 0);
        assert_eq!(c.share(12, alloc::vec![k("1")], &[]), alloc::vec![20]);
        assert!(
            c.share(12, alloc::vec![k("2")], &[]).is_empty(),
            "another key"
        );
        c.release(20);
        assert_eq!(c.share(12, alloc::vec![k("1")], &[]).len(), 0);
    }

    #[test]
    fn a_writer_does_not_wait_for_itself() {
        let mut c = FkClaims::default();
        assert_eq!(c.share(10, alloc::vec![k("1")], &[]).len(), 0);
        assert_eq!(c.exclusive(10, alloc::vec![k("1")], &[]).len(), 0);
    }
}
