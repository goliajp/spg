//! 9.2.0 — table-level locks, as PostgreSQL takes them.
//!
//! DDL waits for the transactions that hold its tables, as on PostgreSQL; without that it could
//! land between another transaction's writes and its COMMIT, and recovery lost that transaction.
//!
//! Each statement takes PostgreSQL's mode on each table it names (a read `AccessShare`, a locking
//! read `RowShare`, a write `RowExclusive`, DDL its command's mode), held to the end of its
//! transaction or, outside one, of itself. A request that cannot be granted is `LockWouldBlock`, in
//! the same wait-for graph as row locks ([`crate::locks::LockTable`]). Outside a transaction a
//! statement keeps nothing until it comes to wait.

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use spg_sql::ast::{MysqlTableOperation, SelectStatement, Statement, TableLockMode};
use spg_storage::row_header::RelId;

use crate::locks::{LockOutcome, WaitPolicy};
use crate::{EngineError, ddl::column_statistics::alters_only_fillfactor};

mod mysql_lock_tables;

/// What an engine made for part of a statement keeps of the whole.
#[derive(Debug)]
pub(crate) struct PartOf {
    pub(crate) view: spg_storage::snapshot::Snapshot,
    pub(crate) session: u32,
    pub(crate) tx: Option<u64>,
}

/// What a statement locks by name.
#[derive(Clone, Debug)]
pub(crate) enum Target {
    Table(String),
    TableOfIndex(String),
    TableOfPgIndex(String),
    TablesOfSequence(String),
}

/// What a statement other than a plain SELECT locks; `read_tables` in `AccessShare`.
pub(crate) fn statement_table_locks(
    stmt: &Statement,
    read_tables: &[String],
) -> Vec<(Target, TableLockMode)> {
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
        Statement::DropTrigger { table, .. }
        | Statement::RenameTrigger { table, .. }
        | Statement::RenameRule { table, .. } => tables(&mut out, [table], M::AccessExclusive),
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
        Statement::MysqlChecksum { tables: t, .. }
        | Statement::MysqlMaintain(MysqlTableOperation::Check, t) => {
            tables(&mut out, t.iter().map(|r| &r.name), M::AccessShare);
        }
        Statement::Vacuum { tables: t, .. }
        | Statement::Analyze(t)
        | Statement::MysqlMaintain(_, t) => {
            tables(&mut out, t.iter().map(|r| &r.name), M::ShareUpdateExclusive)
        }
        Statement::DropIndexes { names, .. } => {
            out.extend(
                names
                    .iter()
                    .map(|name| (Target::TableOfPgIndex(name.clone()), M::AccessExclusive)),
            );
        }
        Statement::DropIndex { name, .. } => {
            out.push((Target::TableOfIndex(name.clone()), M::AccessExclusive));
        }
        Statement::AlterIndex(a) => {
            out.push((Target::TableOfIndex(a.name.clone()), M::AccessExclusive));
        }
        _ if let Some(seq) = moved_sequence(stmt) => {
            out.push((Target::TablesOfSequence(seq.clone()), M::ShareRowExclusive));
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
            Target::TableOfIndex(_) | Target::TableOfPgIndex(_) | Target::TablesOfSequence(_) => {
                None
            }
        })
        .collect();
    for t in read_tables {
        if !named.contains(t) {
            out.push((Target::Table(t.clone()), M::AccessShare));
        }
    }
    out
}

/// The sequence `stmt` renames or moves to another schema. A write to a table
/// that draws from it waits, as on PostgreSQL; a bare `nextval` does not.
const fn moved_sequence(stmt: &Statement) -> Option<&String> {
    use spg_sql::ast::AlterObjectKind::Sequence;
    match stmt {
        Statement::AlterSequence(s) if s.rename_to.is_some() => Some(&s.name),
        Statement::AlterObjectRename {
            kind: Sequence,
            name,
            ..
        }
        | Statement::AlterObjectSetSchema {
            kind: Sequence,
            name,
            ..
        } => Some(name),
        _ => None,
    }
}

/// PostgreSQL 18's mode per `ALTER TABLE` subaction (measured): mostly `AccessExclusive`; `VALIDATE
/// CONSTRAINT` / `CLUSTER ON` `ShareUpdateExclusive`; `ADD FOREIGN KEY` `ShareRowExclusive` on both
/// tables, or a referenced row could be deleted under the new constraint.
fn alter_table_locks(
    out: &mut Vec<(Target, TableLockMode)>,
    a: &spg_sql::ast::AlterTableStatement,
) {
    use TableLockMode as M;
    use spg_sql::ast::AlterTableTarget as T;
    if alters_only_fillfactor(a) {
        out.push((Target::Table(a.name.clone()), M::ShareUpdateExclusive));
        return;
    }
    if a.targets.is_empty() {
        out.push((Target::Table(a.name.clone()), M::AccessExclusive));
    }
    for t in &a.targets {
        let mode = match t {
            T::SetFillFactor(_) => continue,
            T::ValidateConstraint { .. } | T::ClusterOn { .. } => M::ShareUpdateExclusive,
            T::AddForeignKey(fk) => {
                out.push((Target::Table(fk.parent_table.clone()), M::ShareRowExclusive));
                M::ShareRowExclusive
            }
            _ => M::AccessExclusive,
        };
        // a sequence can be renamed and moved as a table
        if matches!(t, T::RenameTable { .. } | T::SetSchema(_)) {
            let seq = Target::TablesOfSequence(a.name.clone());
            out.push((seq, M::ShareRowExclusive));
        }
        out.push((Target::Table(a.name.clone()), mode));
    }
}

/// Does `stmt` take a mode stronger than a write's — DDL, maintenance?
const fn takes_a_strong_lock(stmt: &Statement) -> bool {
    use MysqlTableOperation as O;
    matches!(
        stmt,
        Statement::DropTable { .. }
            | Statement::Truncate { .. }
            | Statement::AlterTable(_)
            | Statement::CreateIndex(_)
            | Statement::CreateTrigger(_)
            | Statement::DropTrigger { .. }
            | Statement::RenameTrigger { .. }
            | Statement::RenameRule { .. }
            | Statement::RefreshMaterializedView { .. }
            | Statement::RenameTables(_)
            | Statement::Vacuum { .. }
            | Statement::Analyze(_)
            | Statement::MysqlMaintain(O::Analyze | O::Optimize | O::Repair | O::Flush, _)
            | Statement::DropIndex { .. }
            | Statement::DropIndexes { .. }
            | Statement::AlterIndex(_)
    ) || moved_sequence(stmt).is_some()
}

impl crate::Engine {
    pub(crate) fn take_statement_locks(
        &self,
        stmt: &Statement,
    ) -> Result<Vec<String>, EngineError> {
        if matches!(stmt, Statement::Select(_) | Statement::LockTable { .. }) {
            return Ok(Vec::new());
        }
        self.check_mysql_locked_statement(stmt)?;
        if !self.table_locks_needed() && !takes_a_strong_lock(stmt) && !self.statement_waits() {
            if let crate::TxStmtClass::Dml(written) = crate::classify_stmt_for_tx(stmt) {
                let wants = written
                    .into_iter()
                    .map(|t| (Target::Table(t), TableLockMode::RowExclusive));
                self.stmt_table_wants.lock().extend(wants);
            }
            return Ok(Vec::new());
        }
        let read_tables = crate::transaction::read_tables_of(stmt);
        let mut wanted = statement_table_locks(stmt, &read_tables);
        self.adjust_metadata_alter_locks(stmt, &mut wanted);
        let mut locked = self.take_table_locks(wanted, WaitPolicy::Wait)?;
        if matches!(stmt, Statement::AlterTable(s) if alters_only_fillfactor(s)) {
            // this lock admits other writers, so the transaction cannot keep its table copy as-is
            locked.clear();
        }
        Ok(locked)
    }

    /// Must a read or write of this statement be recorded: it runs in a transaction, or a strong
    /// mode is held or waited for somewhere.
    fn table_locks_needed(&self) -> bool {
        self.locks_in_tx() || self.shared.rel_strong.load(Ordering::Acquire) != 0
    }

    /// 9.2.0 — `AccessShare` on every table a SELECT reads; `RowShare` for one with a locking
    /// clause.
    pub(crate) fn take_select_locks(&self, s: &SelectStatement) -> Result<(), EngineError> {
        self.check_mysql_locked_select(s)?;
        if !self.table_locks_needed() && (s.locking.is_none() || !self.statement_waits()) {
            self.end_met_request();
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

    /// The lock the statement waited for is free: its request goes.
    fn end_met_request(&self) {
        if self.rel_lock_waiting.swap(false, Ordering::Relaxed) {
            let owner = self.session_id();
            self.shared.locks.lock().release_relations_of(owner);
        }
    }

    /// PostgreSQL's `LOCK TABLE` or MySQL's `LOCK TABLES` / `UNLOCK TABLES`.
    pub(crate) fn exec_lock_statement(
        &mut self,
        stmt: &Statement,
    ) -> Result<crate::QueryResult, EngineError> {
        match stmt {
            Statement::LockTable {
                names,
                mode,
                nowait,
            } => self.exec_lock_table(names, *mode, *nowait),
            Statement::MysqlLockTables(tables) => self.exec_mysql_lock_tables(tables),
            _ => unreachable!("not a LOCK statement"),
        }
    }

    /// `LOCK [TABLE] name [, …] [IN mode MODE] [NOWAIT]`, in a transaction or a body.
    fn exec_lock_table(
        &mut self,
        names: &[String],
        mode: TableLockMode,
        nowait: bool,
    ) -> Result<crate::QueryResult, EngineError> {
        if self.sess().routine_depth == 0 && !self.current_tx.is_some_and(|tx| self.is_tx_open(tx))
        {
            return Err(EngineError::Unsupported(String::from(
                "LOCK TABLE can only be used in transaction blocks",
            )));
        }
        self.require_written_usage(&names.iter().map(String::as_str).collect::<Vec<_>>())?;
        for n in names {
            if self.active_catalog().get(n).is_none() {
                return Err(EngineError::Storage(
                    spg_storage::StorageError::TableNotFound { name: n.clone() },
                ));
            }
            self.require_lock_privilege(n, mode)?;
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

    /// Each target as the table it names (relation, key, mode), in one order for every statement so
    /// two that lock the same tables do not deadlock on the order alone. A name that is not a table
    /// (a view, a typo) is left for the statement to answer for.
    pub(crate) fn resolve_table_targets(
        &self,
        wanted: Vec<(Target, TableLockMode)>,
    ) -> Vec<(RelId, String, TableLockMode)> {
        let cat = self.active_catalog();
        let mut rels: Vec<(RelId, String, TableLockMode)> = Vec::with_capacity(wanted.len());
        for (target, mode) in wanted {
            let mut lock = |t: &spg_storage::Table| {
                rels.push((t.rel_id(), t.schema().name.clone(), mode));
            };
            match &target {
                Target::Table(n) => cat.get(n).into_iter().for_each(lock),
                Target::TableOfIndex(ix) => cat
                    .iter_tables()
                    .find(|t| t.indices().iter().any(|i| i.name == *ix))
                    .into_iter()
                    .for_each(lock),
                Target::TableOfPgIndex(name) => {
                    if let Some(index) = crate::ddl::index_drop::named_index(cat, name) {
                        cat.get_by_key(&index.table).into_iter().for_each(lock);
                    }
                }
                Target::TablesOfSequence(s) => {
                    for t in crate::ddl::sequence_rename::tables_naming_sequence(cat, s) {
                        lock(t);
                    }
                }
            }
        }
        rels.sort_by_key(|(rel, _, mode)| (rel.0, *mode));
        rels.dedup_by_key(|(rel, _, mode)| (rel.0, *mode));
        rels
    }

    fn take_table_locks(
        &self,
        wanted: Vec<(Target, TableLockMode)>,
        policy: WaitPolicy,
    ) -> Result<Vec<String>, EngineError> {
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let in_tx = self.locks_in_tx();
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
            self.end_met_request();
            return Ok(Vec::new());
        }
        // outside a transaction what it takes now goes when it ends; it is
        // taken again, and kept, if the statement comes to wait
        if !keeps {
            self.stmt_table_wants.lock().extend(wanted.iter().cloned());
        }
        let rels = self.resolve_table_targets(wanted);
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
        let replays = crate::replay_mode::active();
        let policy = if replays { WaitPolicy::Wait } else { policy };
        let mut locks = self.shared.locks.lock();
        let mut outcome = Ok(());
        for (rel, name, mode) in rels {
            match locks.acquire_relation(rel, mode, owner, version, policy) {
                LockOutcome::Granted => {}
                LockOutcome::Deadlock { victim } if victim == version => {
                    outcome = Err(self.deadlock());
                    break;
                }
                wait @ (LockOutcome::WouldBlock { .. } | LockOutcome::Deadlock { .. }) => {
                    if replays && matches!(wait, LockOutcome::WouldBlock { .. }) {
                        locks.step_back(owner, version, in_tx);
                    } else {
                        self.rel_lock_waiting.store(true, Ordering::Relaxed);
                    }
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
        // outside a transaction the request was for the wait; one still waiting keeps its place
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

    /// What an engine made for part of this statement needs of it.
    pub(crate) fn as_whole(&self) -> PartOf {
        PartOf {
            view: self.current_snapshot(),
            session: self.session_id(),
            tx: self.locks_in_tx().then(|| self.lock_version()),
        }
    }

    /// Whether the locks of this statement last as long as a transaction.
    pub(crate) fn locks_in_tx(&self) -> bool {
        self.own_open_tx().is_some() || self.part_of.as_ref().is_some_and(|p| p.tx.is_some())
    }

    /// The writer version a table lock is taken under: the transaction's
    /// (or its savepoint's), or this statement's, fresh if it has none.
    pub(crate) fn lock_version(&self) -> u64 {
        if let Some(v) = self.part_of.as_ref().and_then(|p| p.tx) {
            return v;
        }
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

    /// 9.2.0 — the table locks of this session end, and its transaction-level advisory locks: its
    /// transaction has, or its statement outside one has (unless that statement is waiting for one,
    /// and keeps its place in the queue for its next try).
    pub(crate) fn release_session_table_locks(&self) {
        self.advisory_end_transaction();
        let owner = self.session_id();
        let mut locks = self.shared.locks.lock();
        locks.release_relations_of(owner);
        self.shared
            .rel_strong
            .store(locks.strong_relation_locks(), Ordering::Release);
    }

    /// 9.2.0 — this session gave up waiting: its requests leave the queues (and, outside a
    /// transaction, what its statement held is released).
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
