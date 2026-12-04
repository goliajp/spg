//! 9.2.0 — MySQL's `LOCK TABLES` / `UNLOCK TABLES`.
//!
//! MySQL 9.7.4 (measured): `LOCK TABLES t WRITE` keeps every other session
//! from reading or writing `t`, `READ` from writing it; the locks last past
//! the session's statements and transactions until `UNLOCK TABLES`, the
//! next `LOCK TABLES`, `START TRANSACTION` or the end of the session. Other
//! sessions wait for them up to `lock_wait_timeout` (1205), not
//! `innodb_lock_wait_timeout`. While it holds them the session may use only
//! the tables it locked (1100) and may not write one it locked READ (1099).
//!
//! They are table locks of the session in the same lock table as the
//! others, `WRITE` as `AccessExclusive` and `READ` as `Share`, marked held
//! so that the end of a statement or transaction does not release them.

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use spg_sql::ast::{SelectStatement, Statement, TableLockMode};
use spg_storage::row_header::RelId;

use crate::locks::{LockOutcome, WaitPolicy};
use crate::{EngineError, QueryResult};

const fn mode_of(write: bool) -> TableLockMode {
    if write {
        TableLockMode::AccessExclusive
    } else {
        TableLockMode::Share
    }
}

/// The name MySQL's messages give a table: without its database.
fn shown(name: &str) -> &str {
    name.rsplit(['.', '\0']).next().unwrap_or(name)
}

impl crate::Engine {
    pub(crate) fn exec_mysql_lock_tables(
        &mut self,
        tables: &[(String, bool)],
    ) -> Result<QueryResult, EngineError> {
        let owner = self.session_id();
        self.release_mysql_holds_of(owner);
        let mut wanted: Vec<(RelId, TableLockMode)> = Vec::new();
        for (name, write) in tables {
            let Some(t) = self.active_catalog().get(name) else {
                return Err(EngineError::Storage(
                    spg_storage::StorageError::TableNotFound { name: name.clone() },
                ));
            };
            let rel = t.rel_id();
            self.require_lock_privilege(name, mode_of(*write))?;
            wanted.push((rel, mode_of(*write)));
        }
        // one lock per table, the stronger; in one order, so two sessions
        // locking the same tables cannot deadlock on the order alone
        wanted.sort_by_key(|(rel, mode)| (rel.0, core::cmp::Reverse(*mode)));
        wanted.dedup_by_key(|(rel, _)| rel.0);
        let version = self.lock_version();
        let mut locks = self.shared.locks.lock();
        let mut outcome = Ok(());
        for &(rel, mode) in &wanted {
            match locks.acquire_relation(rel, mode, owner, version, WaitPolicy::Wait) {
                LockOutcome::Granted => {}
                LockOutcome::Deadlock { victim } if victim == version => {
                    outcome = Err(self.deadlock());
                    break;
                }
                _ => {
                    self.rel_lock_waiting.store(true, Ordering::Relaxed);
                    locks.mark_relation_wait(owner, self.clock.map(|c| c()));
                    outcome = Err(EngineError::LockWouldBlock);
                    break;
                }
            }
        }
        if outcome.is_ok() {
            for &(rel, mode) in &wanted {
                locks.hold_relation(rel, mode, owner);
            }
            self.rel_lock_waiting.store(false, Ordering::Relaxed);
        }
        self.shared
            .rel_strong
            .store(locks.strong_relation_locks(), Ordering::Release);
        outcome.map(|()| QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    pub(crate) fn exec_mysql_unlock_tables(&self) -> QueryResult {
        self.release_mysql_holds_of(self.session_id());
        QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        }
    }

    /// Session `owner`'s `LOCK TABLES` locks end.
    pub(crate) fn release_mysql_holds_of(&self, owner: u32) {
        let mut locks = self.shared.locks.lock();
        locks.release_holds_of(owner);
        self.shared
            .rel_strong
            .store(locks.strong_relation_locks(), Ordering::Release);
    }

    /// The client's own `START TRANSACTION` gives up the session's `LOCK TABLES` locks (a
    /// transaction the host opens for `autocommit = 0` or `COMMIT AND CHAIN` does not).
    pub fn release_mysql_table_locks(&self) {
        self.release_mysql_holds_of(self.session_id());
    }

    /// The calling session's `LOCK TABLES` locks; none outside MySQL.
    fn mysql_holds(&self) -> Vec<(RelId, TableLockMode)> {
        if !self.sess().speaks_mysql || self.shared.rel_strong.load(Ordering::Acquire) == 0 {
            return Vec::new();
        }
        self.shared.locks.lock().holds_of(self.session_id())
    }

    /// Does the session hold tables by `LOCK TABLES`?
    pub(crate) fn mysql_holds_tables(&self) -> bool {
        !self.mysql_holds().is_empty()
    }

    /// A statement of a session holding `LOCK TABLES` locks uses only the
    /// tables it locked, and writes only those it locked `WRITE`.
    pub(crate) fn check_mysql_locked_statement(&self, stmt: &Statement) -> Result<(), EngineError> {
        let holds = self.mysql_holds();
        if holds.is_empty() {
            return Ok(());
        }
        let writes = match stmt {
            Statement::CreateTable(c) if !c.temporary => {
                return Err(not_locked(&c.name));
            }
            Statement::DropTable {
                names,
                temporary: false,
                ..
            } => {
                // a table that does not exist was not locked either
                let cat = self.active_catalog();
                if let Some(n) = names.iter().find(|n| cat.get(n).is_none()) {
                    return Err(not_locked(n));
                }
                names.clone()
            }
            _ => match crate::classify_stmt_for_tx(stmt) {
                crate::TxStmtClass::Dml(written) => written,
                _ => Vec::new(),
            },
        };
        let reads = crate::transaction::read_tables_of(stmt);
        self.check_against(&holds, &reads, &writes)
    }

    pub(crate) fn check_mysql_locked_select(&self, s: &SelectStatement) -> Result<(), EngineError> {
        let holds = self.mysql_holds();
        if holds.is_empty() {
            return Ok(());
        }
        let reads = crate::transaction::read_tables_of_select(s);
        self.check_against(&holds, &reads, &[])
    }

    fn check_against(
        &self,
        holds: &[(RelId, TableLockMode)],
        reads: &[String],
        writes: &[String],
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let temp = &self.sess().temp_tables;
        for (name, write) in
            (writes.iter().map(|n| (n, true))).chain(reads.iter().map(|n| (n, false)))
        {
            if temp.contains(name.as_str()) {
                continue;
            }
            // a name that is no table here (a view of the system catalog)
            // is the statement's to answer for
            let Some(t) = cat.get(name) else {
                continue;
            };
            let rel = t.rel_id();
            match holds.iter().find(|(r, _)| *r == rel) {
                None => return Err(not_locked(name)),
                Some((_, TableLockMode::Share)) if write => {
                    return Err(EngineError::Unsupported(format!(
                        "Table '{}' was locked with a READ lock and can't be updated",
                        shown(name)
                    )));
                }
                Some(_) => {}
            }
        }
        Ok(())
    }
}

fn not_locked(name: &str) -> EngineError {
    EngineError::Unsupported(format!(
        "Table '{}' was not locked with LOCK TABLES",
        shown(name)
    ))
}
