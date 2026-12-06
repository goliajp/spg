//! 8.0.3 — a unique key another transaction has written and not
//! committed.
//!
//! A transaction writes into its own shadow catalog, and the shadow's
//! writes reach the committed catalog at COMMIT, where they are
//! re-checked for uniqueness. So until COMMIT no other session can see
//! the key, and two sessions that write the same key both succeed at the
//! statement and one of them is refused at COMMIT with 40001:
//!
//! ```text
//!   A: BEGIN; INSERT (k=1)            -- told INSERT 0 1
//!   B: INSERT (k=1)                   -- PG waits for A; SPG inserted
//!   A: COMMIT                         -- PG commits; SPG 40001, A's
//!                                         whole transaction is gone
//! ```
//!
//! PostgreSQL gives the key to the FIRST WRITER: B's uniqueness check
//! sees A's in-progress row and waits for A to end, then fails with
//! 23505 if A committed or proceeds if A rolled back — and `ON CONFLICT
//! DO NOTHING` / `DO UPDATE` wait the same way, then see A's row.
//! Measured on PG 18.6, B waited 1.51 s of the 1.5 s A still held.
//!
//! This asks that question before an INSERT arbitrates: does any OTHER
//! live transaction hold an uncommitted row whose key, under any unique
//! constraint or unique index of the table, is one this statement is
//! about to write? If so the statement returns `LockWouldBlock` and the
//! host retries it with the engine lock released — the same wait a row
//! lock takes — and on the retry the holder has either committed (its
//! row is visible and the ordinary paths answer) or rolled back (the
//! key is free).
//!
//! It was reported against 8.0.0 as a regression and it is not one: the
//! same client-held transaction behaves identically on 7.40.11. What
//! 8.0.0 changed is that `pg_sleep` began to sleep — the report's probe
//! held its transaction with `pg_sleep(2)`, which on 7.40.11 returned in
//! 0.4 ms, so A committed before B arrived.
//!
//! The keys are computed by the same functions the uniqueness check
//! uses (`uniqueness_constraint_fold`, `UniqueIndexKeyer`), so a
//! collated, expression or partial key agrees with the check that will
//! run after the wait.
//!
//! 9.2.0 — the holder CLAIMS its keys, in the same step that found no
//! one else holding them ([`UniqueClaims`], in the engine's shared
//! state); a waiter reads the claims. Until then the waiter found holders
//! by scanning every other open transaction's writes, which reads another
//! connection's private catalog — impossible once connections run their
//! statements at the same time — and missed a table the holder had
//! written through MERGE, whose writes were not recorded as touching it
//! (a second writer of the key got through and the first failed at
//! COMMIT with 40001). A claim ends with its transaction
//! ([`crate::Engine::release_tx_locks`]). A transaction that deletes a row
//! it inserted keeps the claim until it ends, so a second writer can wait
//! for a key it would not have had to: the wait ends as the holder does,
//! and the answer after it is the right one.

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

use crate::EngineError;
use crate::locks::LockOutcome;

/// A unique key as a claim names it: the table (by its stored name), the
/// rule (a uniqueness constraint or a unique index), the folded key.
type ClaimKey = (String, String, String);

/// 9.2.0 — the uncommitted unique keys of every open transaction, each
/// held by the writer version that claimed it first.
#[derive(Debug, Default)]
pub(crate) struct UniqueClaims {
    held: hashbrown::HashMap<ClaimKey, u64>,
    by_version: BTreeMap<u64, Vec<ClaimKey>>,
}

impl UniqueClaims {
    /// The other versions holding any of `keys`, each once.
    fn holders(&self, keys: &[ClaimKey], me: Option<u64>) -> Vec<u64> {
        let mut out: Vec<u64> = Vec::new();
        for k in keys {
            if let Some(&v) = self.held.get(k)
                && Some(v) != me
                && !out.contains(&v)
            {
                out.push(v);
            }
        }
        out
    }

    fn claim(&mut self, v: u64, keys: Vec<ClaimKey>) {
        let mine = self.by_version.entry(v).or_default();
        for k in keys {
            if !self.held.contains_key(&k) {
                self.held.insert(k.clone(), v);
                mine.push(k);
            }
        }
    }

    /// Every claim of `v`, at its transaction's end.
    pub(crate) fn release(&mut self, v: u64) {
        let mine = self.by_version.remove(&v).unwrap_or_default();
        let freed = !mine.is_empty();
        for k in mine {
            self.held.remove(&k);
        }
        crate::lock_waits::note_release_if(freed);
    }

    pub(crate) fn clear(&mut self) {
        self.held.clear();
        self.by_version.clear();
    }
}

impl crate::Engine {
    /// Wait (by `LockWouldBlock`) while another live transaction holds
    /// an uncommitted key that `rows` would write into `table`; inside a
    /// transaction, claim the keys when no one else does.
    ///
    /// An autocommit statement costs one map check when no transaction
    /// holds any key, which is every single-session workload.
    ///
    /// `changed`: for an UPDATE, the columns it changed. A rule whose key
    /// they cannot move is skipped: the row holds that key committed
    /// already, so a second writer of it meets the committed row, as it
    /// always did.
    pub(crate) fn wait_for_uncommitted_unique_keys(
        &mut self,
        table: &str,
        rows: &[Vec<Value<'static>>],
        changed: Option<&hashbrown::HashSet<usize>>,
    ) -> Result<(), EngineError> {
        let my_version = self.own_writer_version();
        if rows.is_empty()
            || (my_version.is_none() && self.shared.unique_claims.lock().held.is_empty())
        {
            return Ok(());
        }
        let keys = self.unique_claim_keys(table, rows, changed)?;
        let holders = {
            let mut claims = self.shared.unique_claims.lock();
            let holders = claims.holders(&keys, my_version);
            if holders.is_empty()
                && let Some(v) = my_version
            {
                claims.claim(v, keys);
            }
            holders
        };
        self.wait_for_versions(&holders)
    }

    /// 9.2.0 — let the statement wait until the transactions writing
    /// under `holders` end (see [`Self::waiting_for`]); `Ok` when there
    /// are none. Shared by the unique-key wait and the foreign-key checks.
    pub(crate) fn wait_for_versions(&mut self, holders: &[u64]) -> Result<(), EngineError> {
        if !holders.is_empty() {
            return Err(self.waiting_for(holders));
        }
        if let Some(v) = self.waiter_identity() {
            self.shared.locks.lock().clear_wait(v);
        }
        Ok(())
    }

    /// 9.2.0 — the answer of a statement that must wait for the
    /// transactions writing under `holders` (not empty) to end:
    /// `LockWouldBlock`, which the host answers by running it again once
    /// they have, or `LockDeadlock` when waiting would close a cycle and
    /// this transaction is the one to give way.
    pub(crate) fn waiting_for(&mut self, holders: &[u64]) -> EngineError {
        // a statement that has written nothing yet still waits under an
        // identity, or its wait is invisible to `pg_locks` and to the
        // deadlock check, and it holds no lock on its table meanwhile
        let version = self.writer_version_for_current_stmt();
        let v = self.lock_identity(version);
        self.note_wait(holders, None, v);
        let mut locks = self.shared.locks.lock();
        let outcome = locks.wait_on_versions(v, holders);
        self.capture_transaction_deadlock(&locks, &outcome, v);
        match outcome {
            LockOutcome::Deadlock { victim } if victim == v => EngineError::LockDeadlock,
            _ => EngineError::LockWouldBlock,
        }
    }

    /// The identity this statement waits under: its transaction's writer
    /// version, or, outside one, the one it keeps across its tries (see
    /// `lock_waits`).
    fn waiter_identity(&self) -> Option<u64> {
        self.own_writer_version()
            .or(self.stmt_writer_version)
            .map(|v| self.lock_identity(v))
    }

    fn own_writer_version(&self) -> Option<u64> {
        self.current_tx
            .and_then(|tx| self.tx_writer_versions.get(&tx).copied())
    }

    /// The keys `rows` would claim in `table`, under every uniqueness
    /// constraint and unique index it has.
    fn unique_claim_keys(
        &self,
        table: &str,
        rows: &[Vec<Value<'static>>],
        changed: Option<&hashbrown::HashSet<usize>>,
    ) -> Result<Vec<ClaimKey>, EngineError> {
        let Some(t) = self.active_catalog().get_by_key(table) else {
            return Ok(Vec::new());
        };
        let schema = t.schema();
        let mysql = self.sess().speaks_mysql;
        let keyers: Vec<crate::constraints::UniqueIndexKeyer<'_>> = t
            .indices()
            .iter()
            .filter(|i| i.is_unique)
            .map(|i| {
                crate::constraints::UniqueIndexKeyer::new(i, schema, mysql)
                    .map(|k| k.calling(Some(self.active_catalog())))
            })
            .filter(|k| {
                !k.as_ref()
                    .is_ok_and(|k| changed.is_some_and(|c| !k.could_change(c)))
            })
            .collect::<Result<_, _>>()?;
        let ucs: Vec<&spg_storage::UniquenessConstraint> = schema
            .uniqueness_constraints
            .iter()
            .filter(|uc| changed.is_none_or(|c| uc.columns.iter().any(|col| c.contains(col))))
            .collect();
        let mut out: Vec<ClaimKey> = Vec::new();
        if ucs.is_empty() && keyers.is_empty() {
            return Ok(out);
        }
        // A constraint is named by what it constrains; an index by its
        // name. Only a key under the same rule is the same claim.
        let rule_names: Vec<String> = ucs
            .iter()
            .map(|uc| alloc::format!("c{}{:?}", u8::from(uc.is_primary_key), uc.columns))
            .chain(keyers.iter().map(|k| alloc::format!("i{}", k.index_name())))
            .collect();
        for values in rows {
            let mut rule = 0;
            for uc in &ucs {
                if let Some(k) = crate::constraints::uniqueness_constraint_claimed_key(
                    uc,
                    schema,
                    mysql,
                    Some(self.active_catalog()),
                    values,
                ) {
                    out.push((schema.name.clone(), rule_names[rule].clone(), k));
                }
                rule += 1;
            }
            for k in &keyers {
                if let Some(key) = k.claimed_key(values)? {
                    out.push((schema.name.clone(), rule_names[rule].clone(), key));
                }
                rule += 1;
            }
        }
        Ok(out)
    }
}
