//! 9.2.0 — table-level locks.
//!
//! SPG had none: `LOCK TABLE` only checked that its tables existed, and DDL
//! ran as soon as it had the database to itself. With transactions writing
//! the committed tables in place, a DDL statement could run between another
//! transaction's writes and its COMMIT, and the log then held the COMMIT's
//! rows after the DDL that changed their table: measured, `ALTER COLUMN …
//! TYPE bigint` beside an open transaction that went on to commit lost that
//! transaction at the next recovery (its rows were `int`, the column no
//! longer was, and replay refused them). PostgreSQL makes the DDL wait for
//! the transaction; so does this.
//!
//! Each statement takes PostgreSQL's mode on each table it names — a read
//! `AccessShare`, a locking read `RowShare`, a write `RowExclusive`, and
//! DDL the mode PostgreSQL's command takes — held to the end of its
//! transaction (a statement outside one: to its end). A request that
//! cannot be granted is `LockWouldBlock`, the same wait a row lock takes,
//! in the same wait-for graph ([`crate::locks::LockTable`]).
//!
//! Outside a transaction a statement keeps no table lock: statements that
//! take a conflicting one — DDL and `LOCK TABLE` — run alone, so none can
//! run beside it. It only waits while one is held or waited for, and
//! while no strong mode (one that blocks a write) is held or waited for
//! anywhere a read or a write does not even look: none is granted while
//! such a statement runs, and one that starts afterwards sees the count.
//! Inside a transaction every lock is recorded to the transaction's end,
//! because a DDL statement must find the transactions that read or wrote
//! its table since.

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use spg_sql::ast::{SelectStatement, Statement, TableLockMode};
use spg_storage::row_header::RelId;

use crate::EngineError;
use crate::locks::{LockOutcome, WaitPolicy};

/// What a statement locks: a table by name, or the table an index of this
/// name belongs to.
enum Target {
    Table(String),
    TableOfIndex(String),
}

/// The table locks a statement other than a plain SELECT takes: its
/// targets in its write or DDL mode, and what it reads (`read_tables`) in
/// `AccessShare`.
fn statement_table_locks(stmt: &Statement, read_tables: &[String]) -> Vec<(Target, TableLockMode)> {
    use TableLockMode as M;
    fn tables<'a>(
        out: &mut Vec<(Target, TableLockMode)>,
        names: impl IntoIterator<Item = &'a String>,
        mode: TableLockMode,
    ) {
        for n in names {
            out.push((Target::Table(n.clone()), mode));
        }
    }
    let mut out: Vec<(Target, TableLockMode)> = Vec::new();
    match stmt {
        Statement::DropTable { names, .. } => tables(&mut out, names, M::AccessExclusive),
        Statement::Truncate { tables: names, .. } => tables(&mut out, names, M::AccessExclusive),
        Statement::AlterTable(a) => alter_table_locks(&mut out, a),
        Statement::CreateIndex(c) => tables(
            &mut out,
            [&c.table],
            if c.concurrently {
                M::ShareUpdateExclusive
            } else {
                M::Share
            },
        ),
        Statement::CreateTrigger(c) => tables(&mut out, [&c.table], M::ShareRowExclusive),
        Statement::DropTrigger { table, .. } => tables(&mut out, [table], M::AccessExclusive),
        Statement::RefreshMaterializedView { name, .. } => {
            tables(&mut out, [name], M::AccessExclusive);
        }
        Statement::RenameTables(pairs) => {
            tables(
                &mut out,
                pairs.iter().map(|(from, _)| from),
                M::AccessExclusive,
            );
        }
        Statement::Vacuum { table: Some(t), .. } | Statement::Analyze(Some(t)) => {
            tables(&mut out, [t], M::ShareUpdateExclusive)
        }
        Statement::DropIndex { name, .. } => {
            out.push((Target::TableOfIndex(name.clone()), M::AccessExclusive));
        }
        Statement::AlterIndex(a) => {
            out.push((Target::TableOfIndex(a.name.clone()), M::AccessExclusive));
        }
        _ => {
            if let crate::TxStmtClass::Dml(written) = crate::classify_stmt_for_tx(stmt) {
                tables(&mut out, &written, M::RowExclusive);
            }
        }
    }
    let named: Vec<String> = out
        .iter()
        .filter_map(|(t, _)| match t {
            Target::Table(n) => Some(n.clone()),
            Target::TableOfIndex(_) => None,
        })
        .collect();
    for t in read_tables {
        if !named.contains(t) {
            out.push((Target::Table(t.clone()), M::AccessShare));
        }
    }
    out
}

/// 9.2.0 — the modes PostgreSQL 18 takes for each subaction of an
/// `ALTER TABLE`, measured: most take `AccessExclusive`; `VALIDATE
/// CONSTRAINT` and `CLUSTER ON` take `ShareUpdateExclusive`, which lets
/// reads and writes go on; `ADD FOREIGN KEY` takes `ShareRowExclusive` on
/// the table AND on the table it references. That last one was missing,
/// and it was not only a matter of waiting: while one transaction added a
/// foreign key, another could delete the row it references and commit
/// first, leaving the constraint in place over a row that breaks it.
/// A subaction accepted without effect leaves no target, and keeps
/// `AccessExclusive`.
fn alter_table_locks(
    out: &mut Vec<(Target, TableLockMode)>,
    a: &spg_sql::ast::AlterTableStatement,
) {
    use TableLockMode as M;
    use spg_sql::ast::AlterTableTarget as T;
    if a.targets.is_empty() {
        out.push((Target::Table(a.name.clone()), M::AccessExclusive));
    }
    for t in &a.targets {
        let mode = match t {
            T::ValidateConstraint { .. } | T::ClusterOn { .. } => M::ShareUpdateExclusive,
            T::AddForeignKey(fk) => {
                out.push((Target::Table(fk.parent_table.clone()), M::ShareRowExclusive));
                M::ShareRowExclusive
            }
            _ => M::AccessExclusive,
        };
        out.push((Target::Table(a.name.clone()), mode));
    }
}

/// Does `stmt` take a mode stronger than a write's — DDL, maintenance?
const fn takes_a_strong_lock(stmt: &Statement) -> bool {
    matches!(
        stmt,
        Statement::DropTable { .. }
            | Statement::Truncate { .. }
            | Statement::AlterTable(_)
            | Statement::CreateIndex(_)
            | Statement::CreateTrigger(_)
            | Statement::DropTrigger { .. }
            | Statement::RefreshMaterializedView { .. }
            | Statement::RenameTables(_)
            | Statement::Vacuum { .. }
            | Statement::Analyze(_)
            | Statement::DropIndex { .. }
            | Statement::AlterIndex(_)
    )
}

impl crate::Engine {
    /// 9.2.0 — the table locks `stmt` takes before it runs. A plain
    /// SELECT takes its own where it is executed ([`Self::take_select_locks`])
    /// and `LOCK TABLE` in [`Self::exec_lock_table`].
    /// The tables it took a mode stronger than a write's on come back.
    pub(crate) fn take_statement_locks(
        &self,
        stmt: &Statement,
    ) -> Result<Vec<String>, EngineError> {
        if matches!(stmt, Statement::Select(_) | Statement::LockTable { .. }) {
            return Ok(Vec::new());
        }
        if !self.table_locks_needed() && !takes_a_strong_lock(stmt) && !self.statement_waits() {
            return Ok(Vec::new());
        }
        let read_tables = crate::transaction::read_tables_of(stmt);
        let wanted = statement_table_locks(stmt, &read_tables);
        self.take_table_locks(wanted, WaitPolicy::Wait)
    }

    /// Must a read or write of this statement be recorded: it runs in a
    /// transaction, or a strong mode is held or waited for somewhere.
    fn table_locks_needed(&self) -> bool {
        self.own_open_tx().is_some() || self.shared.rel_strong.load(Ordering::Acquire) != 0
    }

    /// 9.2.0 — `AccessShare` on every table a SELECT reads; `RowShare`
    /// for one with a locking clause.
    pub(crate) fn take_select_locks(&self, s: &SelectStatement) -> Result<(), EngineError> {
        if !self.table_locks_needed() && (s.locking.is_none() || !self.statement_waits()) {
            return Ok(());
        }
        let mode = if s.locking.is_some() {
            TableLockMode::RowShare
        } else {
            TableLockMode::AccessShare
        };
        let tables = crate::transaction::read_tables_of_select(s);
        let wanted = tables
            .into_iter()
            .map(|t| (Target::Table(t), mode))
            .collect();
        self.take_table_locks(wanted, WaitPolicy::Wait).map(|_| ())
    }

    /// `LOCK [TABLE] name [, …] [IN mode MODE] [NOWAIT]`.
    pub(crate) fn exec_lock_table(
        &mut self,
        names: &[String],
        mode: TableLockMode,
        nowait: bool,
    ) -> Result<crate::QueryResult, EngineError> {
        if !self.current_tx.is_some_and(|tx| self.is_tx_open(tx)) {
            return Err(EngineError::Unsupported(String::from(
                "LOCK TABLE can only be used in transaction blocks",
            )));
        }
        for n in names {
            if self.active_catalog().get(n).is_none() {
                return Err(EngineError::Storage(
                    spg_storage::StorageError::TableNotFound { name: n.clone() },
                ));
            }
        }
        let wanted = names
            .iter()
            .map(|n| (Target::Table(n.clone()), mode))
            .collect();
        let policy = if nowait {
            WaitPolicy::NoWait
        } else {
            WaitPolicy::Wait
        };
        self.take_table_locks(wanted, policy)?;
        Ok(crate::QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    fn take_table_locks(
        &self,
        wanted: Vec<(Target, TableLockMode)>,
        policy: WaitPolicy,
    ) -> Result<Vec<String>, EngineError> {
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let in_tx = self.own_open_tx().is_some();
        // A statement running again after a wait keeps what it takes, as
        // a transaction does (see `lock_waits`).
        let keeps = in_tx || self.statement_waits();
        let weak = wanted.iter().all(|(_, m)| {
            matches!(
                m,
                TableLockMode::AccessShare | TableLockMode::RowShare | TableLockMode::RowExclusive
            )
        });
        if !keeps && weak && self.shared.rel_strong.load(Ordering::Acquire) == 0 {
            return Ok(Vec::new());
        }
        let mut rels: Vec<(RelId, String, TableLockMode)> = Vec::with_capacity(wanted.len());
        {
            let cat = self.active_catalog();
            for (target, mode) in wanted {
                let table = match &target {
                    Target::Table(n) => cat.get(n),
                    Target::TableOfIndex(ix) => cat
                        .iter_tables()
                        .find(|t| t.indices().iter().any(|i| i.name == *ix)),
                };
                // A name that is not a table (a view, a typo): the statement
                // answers for it as it always did.
                if let Some(t) = table {
                    rels.push((t.rel_id(), t.schema().name.clone(), mode));
                }
            }
        }
        // One order for every statement, so two that lock the same tables
        // do not deadlock on the order alone.
        rels.sort_by_key(|(rel, _, mode)| (rel.0, *mode));
        rels.dedup_by_key(|(rel, _, mode)| (rel.0, *mode));
        let strong: Vec<String> = rels
            .iter()
            .filter(|(_, _, m)| {
                !matches!(
                    m,
                    TableLockMode::AccessShare
                        | TableLockMode::RowShare
                        | TableLockMode::RowExclusive
                )
            })
            .map(|(_, key, _)| key.clone())
            .collect();
        let owner = self.session_id();
        let version = self.lock_version();
        let mut locks = self.shared.locks.lock();
        let mut outcome = Ok(());
        for (rel, name, mode) in rels {
            match locks.acquire_relation(rel, mode, owner, version, policy) {
                LockOutcome::Granted => {}
                LockOutcome::WouldBlock { .. } => {
                    self.rel_lock_waiting.store(true, Ordering::Relaxed);
                    outcome = Err(EngineError::LockWouldBlock);
                    break;
                }
                LockOutcome::Deadlock { victim } if victim == version => {
                    outcome = Err(EngineError::LockDeadlock);
                    break;
                }
                LockOutcome::Deadlock { .. } => {
                    self.rel_lock_waiting.store(true, Ordering::Relaxed);
                    outcome = Err(EngineError::LockWouldBlock);
                    break;
                }
                LockOutcome::NotAvailable | LockOutcome::Skip => {
                    outcome = Err(EngineError::Unsupported(alloc::format!(
                        "could not obtain lock on relation \"{name}\""
                    )));
                    break;
                }
            }
        }
        // Outside a transaction a lock is not kept: nothing that takes a
        // conflicting one can run beside this statement (it runs alone),
        // so what the request was for is the wait. A request still
        // waiting keeps its place.
        if outcome.is_ok() && !keeps {
            locks.release_relations_of(owner);
        }
        if matches!(outcome, Err(EngineError::LockWouldBlock)) {
            locks.mark_relation_wait(owner, self.clock.map(|c| c()));
        }
        self.shared
            .rel_strong
            .store(locks.strong_relation_locks(), Ordering::Release);
        outcome.map(|()| strong)
    }

    /// A transaction working on a copy of the database is about to change
    /// the structure of tables it holds strong locks on. Each it has not
    /// written is taken as it is committed now: the copy may predate a
    /// change another transaction committed to it — the one this statement
    /// waited for — and changing the old one would put that change out of
    /// the database at this transaction's commit (measured: a UNIQUE the
    /// other transaction added vanished, its COMMIT having said COMMIT).
    pub(crate) fn take_locked_tables_as_committed(&mut self, keys: &[String]) {
        if keys.is_empty() {
            return;
        }
        let Some(tx) = self.own_open_tx() else {
            return;
        };
        let Some(st) = self.tx_catalogs.get_mut(&tx) else {
            return;
        };
        if st.in_place {
            return;
        }
        for key in keys {
            if st.catalog.dirty_tables().contains(key) {
                continue;
            }
            st.catalog.adopt_table_from(&self.world.catalog, key);
        }
    }

    /// The writer version a table lock is taken under: the transaction's
    /// (or its savepoint's), or this statement's — a statement that has
    /// none yet gets a fresh one, which only names it in the wait-for
    /// graph; its locks are released with its session's.
    fn lock_version(&self) -> u64 {
        if let Some(tx) = self.current_tx
            && let Some(&v) = self.tx_writer_versions.get(&tx)
        {
            return self
                .tx_catalogs
                .get(&tx)
                .and_then(|st| st.place_savepoints.last())
                .map_or(v, |(_, s)| *s);
        }
        let v = self
            .stmt_writer_version
            .unwrap_or_else(|| self.next_writer_version());
        self.lock_identity(v)
    }

    /// 9.2.0 — the table locks of this session end: its transaction has,
    /// or its statement outside one has (unless that statement is waiting
    /// for one, and keeps its place in the queue for its next try).
    pub(crate) fn release_session_table_locks(&self) {
        let owner = self.session_id();
        let mut locks = self.shared.locks.lock();
        locks.release_relations_of(owner);
        self.shared
            .rel_strong
            .store(locks.strong_relation_locks(), Ordering::Release);
    }

    /// 9.2.0 — this session gave up waiting: its requests leave the queues
    /// (and, outside a transaction, what its statement held is released).
    pub(crate) fn withdraw_session_table_locks(&mut self, in_tx: bool) {
        let owner = self.session_id();
        let mut locks = self.shared.locks.lock();
        if in_tx {
            locks.withdraw_relation_requests(owner);
        } else {
            locks.release_relations_of(owner);
        }
        self.shared
            .rel_strong
            .store(locks.strong_relation_locks(), Ordering::Release);
    }
}
