//! What of an open transaction its commit record will hold.

use spg_sql::ast::Statement;
use spg_sql::tx_control::{TxControl, tx_control};

/// A transaction-control statement the engine accepted.
pub(crate) enum TxLogEvent {
    Begin,
    Commit { chain: bool },
    Rollback { chain: bool },
    Savepoint(String),
    RollbackTo(String),
    Release(String),
}

/// The transaction control `sql` is, if it is any.
pub(crate) fn control(sql: &str) -> Option<TxLogEvent> {
    Some(match tx_control(sql)? {
        TxControl::Begin => TxLogEvent::Begin,
        TxControl::Commit { chain } => TxLogEvent::Commit { chain },
        TxControl::Rollback { chain } => TxLogEvent::Rollback { chain },
        TxControl::Savepoint | TxControl::RollbackTo | TxControl::Release => {
            match spg_sql::parser::parse_statement(sql).ok()? {
                Statement::Savepoint(name) => TxLogEvent::Savepoint(name),
                Statement::RollbackToSavepoint(name) => TxLogEvent::RollbackTo(name),
                Statement::ReleaseSavepoint(name) => TxLogEvent::Release(name),
                _ => return None,
            }
        }
    })
}

/// The bind-final text of each statement of an open transaction that
/// changed something, in order, and where each open savepoint stands.
#[derive(Debug, Default)]
pub(crate) struct TxWalBuffer {
    statements: Vec<String>,
    savepoints: Vec<(String, usize)>,
}

impl TxWalBuffer {
    pub(crate) fn push(&mut self, statement: String) {
        self.statements.push(statement);
    }

    pub(crate) fn into_statements(self) -> Vec<String> {
        self.statements
    }

    pub(crate) fn savepoint(&mut self, name: String) {
        self.savepoints.push((name, self.statements.len()));
    }

    /// What came after the savepoint goes; it stays open.
    pub(crate) fn rollback_to(&mut self, name: &str) {
        if let Some(at) = self.position(name) {
            self.statements.truncate(self.savepoints[at].1);
            self.savepoints.truncate(at + 1);
        }
    }

    pub(crate) fn release(&mut self, name: &str) {
        if let Some(at) = self.position(name) {
            self.savepoints.truncate(at);
        }
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.savepoints.iter().rposition(|(n, _)| n == name)
    }
}
