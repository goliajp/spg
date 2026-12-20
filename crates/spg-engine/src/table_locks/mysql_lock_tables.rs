//! 9.2.0 — MySQL's `LOCK TABLES` / `UNLOCK TABLES`.
//!
//! MySQL 9.7.4 (measured): `LOCK TABLES t WRITE` keeps every other session
//! from reading or writing `t`, `READ` from writing it; the locks last past
//! the session's statements and transactions until `UNLOCK TABLES`, the
//! next `LOCK TABLES`, `START TRANSACTION` or the end of the session. Other
//! sessions wait for them up to `lock_wait_timeout` (1205), not
//! `innodb_lock_wait_timeout`. While it holds them the session may use only
//! the tables it locked (1100) and may not change one it locked READ (1099),
//! by DML or by DDL.
//!
//! They are table locks of the session in the same lock table as the
//! others, `WRITE` as `AccessExclusive` and `READ` as `Share`, marked held
//! so that the end of a statement or transaction does not release them. A
//! view is locked as itself, which a statement naming it needs, and as the
//! tables it draws from, which the session may then also use directly.

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use spg_sql::ast::{LockStrength, SelectStatement, Statement, TableLockMode};
use spg_storage::row_header::RelId;

use crate::locks::{LockOutcome, WaitPolicy};
use crate::table_locks::Target;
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
    /// `LOCK TABLES`, or `UNLOCK TABLES` for an empty list.
    pub(crate) fn exec_mysql_lock_tables(
        &mut self,
        tables: &[(String, bool)],
    ) -> Result<QueryResult, EngineError> {
        let owner = self.session_id();
        self.release_mysql_holds_of(owner);
        let mut wanted: Vec<(RelId, TableLockMode)> = Vec::new();
        let mut views: Vec<(String, bool)> = Vec::new();
        for (name, write) in tables {
            self.require_lock_privilege(name, mode_of(*write))?;
            self.tables_to_lock(name, *write, &mut wanted, &mut views, 0)?;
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
            for (view, write) in views {
                locks.hold_view(owner, view, write);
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

    /// The tables locking `name` locks: itself, or for a view the tables it
    /// draws from, through the views it draws from.
    fn tables_to_lock(
        &self,
        name: &str,
        write: bool,
        wanted: &mut Vec<(RelId, TableLockMode)>,
        views: &mut Vec<(String, bool)>,
        depth: usize,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        if let Some(t) = cat.get(name) {
            wanted.push((t.rel_id(), mode_of(write)));
            return Ok(());
        }
        let Some(view) = cat.view(name).filter(|_| depth < 32) else {
            return Err(EngineError::Storage(
                spg_storage::StorageError::TableNotFound {
                    name: String::from(name),
                },
            ));
        };
        views.push((view.name.clone(), write));
        if let Ok(Statement::Select(sel)) = spg_sql::parser::parse_stored_statement(&view.body) {
            for t in crate::transaction::read_tables_of_select(&sel) {
                self.tables_to_lock(&t, write, wanted, views, depth + 1)?;
            }
        }
        Ok(())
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

    /// Does the session hold tables by `LOCK TABLES`? Never outside MySQL.
    pub(crate) fn mysql_holds_tables(&self) -> bool {
        self.sess().speaks_mysql
            && self.shared.rel_strong.load(Ordering::Acquire) != 0
            && self.shared.locks.lock().holds_any(self.session_id())
    }

    /// A statement of a session holding `LOCK TABLES` locks uses only the
    /// tables it locked, and changes only those it locked `WRITE`.
    pub(crate) fn check_mysql_locked_statement(&self, stmt: &Statement) -> Result<(), EngineError> {
        if !self.mysql_holds_tables() {
            return Ok(());
        }
        match stmt {
            // each table they name is answered for in a row of its own
            Statement::Analyze(_)
            | Statement::MysqlMaintain(..)
            | Statement::MysqlChecksum { .. } => return Ok(()),
            Statement::CreateTable(c) if !c.temporary => return Err(not_locked(&c.name)),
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
            }
            _ => {}
        }
        let reads = crate::transaction::read_tables_of(stmt);
        self.check_against(crate::table_locks::statement_table_locks(stmt, &reads))
    }

    /// Why the session's `LOCK TABLES` locks keep a maintenance statement
    /// from `name`, which a name that does not exist is not locked by either.
    pub(crate) fn mysql_unlocked(&self, name: &str, write: bool) -> Option<String> {
        if !self.mysql_holds_tables() {
            return None;
        }
        let cat = self.active_catalog();
        let checked = if cat.get(name).is_none() && cat.view(name).is_none() {
            Err(not_locked(name))
        } else {
            let mode = if write {
                TableLockMode::AccessExclusive
            } else {
                TableLockMode::AccessShare
            };
            self.check_against(alloc::vec![(Target::Table(String::from(name)), mode)])
        };
        match checked {
            Err(EngineError::Unsupported(message)) => Some(message),
            _ => None,
        }
    }

    pub(crate) fn check_mysql_locked_select(&self, s: &SelectStatement) -> Result<(), EngineError> {
        if !self.mysql_holds_tables() {
            return Ok(());
        }
        // FOR UPDATE changes rows as far as a READ lock is concerned (MySQL 9.7.4: 1099)
        let mode = match s.locking.as_ref().map(|l| l.strength) {
            Some(LockStrength::Update | LockStrength::NoKeyUpdate) => TableLockMode::RowExclusive,
            _ => TableLockMode::AccessShare,
        };
        let reads = crate::transaction::read_tables_of_select(s);
        self.check_against(
            reads
                .into_iter()
                .map(|t| (Target::Table(t), mode))
                .collect(),
        )
    }

    /// Each target is held, and held `WRITE` unless it is only read.
    fn check_against(&self, wanted: Vec<(Target, TableLockMode)>) -> Result<(), EngineError> {
        let owner = self.session_id();
        let (holds, views) = {
            let locks = self.shared.locks.lock();
            (locks.holds_of(owner), locks.held_views_of(owner))
        };
        let cat = self.active_catalog();
        let temp = &self.sess().temp_tables;
        for (target, mode) in wanted {
            let write = mode != TableLockMode::AccessShare;
            let named: Vec<(RelId, String)> = match target {
                Target::Table(n) if temp.contains(n.as_str()) => continue,
                Target::Table(n) => match cat.get(&n) {
                    Some(t) => alloc::vec![(t.rel_id(), n)],
                    None => {
                        // a view is held as itself; any other name that is no table here (a
                        // view of the system catalog, a CTE) is the statement's to answer for
                        if let Some(v) = cat.view(&n) {
                            match views.iter().find(|(h, _)| *h == v.name) {
                                None => return Err(not_locked(&n)),
                                Some((_, false)) if write => return Err(read_locked(&n)),
                                Some(_) => {}
                            }
                        }
                        continue;
                    }
                },
                other => (self
                    .resolve_table_targets(alloc::vec![(other, mode)])
                    .into_iter())
                .map(|(rel, key, _)| (rel, key))
                .collect(),
            };
            for (rel, name) in named {
                match holds.iter().find(|(r, _)| *r == rel) {
                    None => return Err(not_locked(&name)),
                    Some((_, TableLockMode::Share)) if write => return Err(read_locked(&name)),
                    Some(_) => {}
                }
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

fn read_locked(name: &str) -> EngineError {
    EngineError::Unsupported(format!(
        "Table '{}' was locked with a READ lock and can't be updated",
        shown(name)
    ))
}
