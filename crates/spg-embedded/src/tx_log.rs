//! What of an open transaction its commit record will hold.

use spg_engine::SessionImage;
use spg_sql::ast::Statement;
use spg_sql::tx_control::{TxControl, tx_control};

use crate::session_record::{Kind, TxPart};
use crate::split::{Lexing, ends_in_line_comment};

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
/// changed something, in order, in parts of one session image and kind,
/// and where each open savepoint stands: how many statements came before it.
#[derive(Debug, Default)]
pub(crate) struct TxWalBuffer {
    parts: Vec<TxPart>,
    savepoints: Vec<(String, usize)>,
}

impl TxWalBuffer {
    /// `statement`, read as `kind` in the session `payload` holds.
    pub(crate) fn push(&mut self, statement: String, kind: Kind, payload: Option<&[u8]>) {
        let reads = spg_engine::statement_session_reads().unwrap_or_default();
        match self.parts.last_mut() {
            Some(last)
                if reads.is_empty()
                    && last.reads.is_empty()
                    && last.kind == kind
                    && last.payload.as_deref() == payload =>
            {
                last.statements.push(statement);
            }
            _ => self.parts.push(TxPart {
                kind,
                payload: payload.map(<[u8]>::to_vec),
                reads,
                statements: vec![statement],
            }),
        }
    }

    pub(crate) fn into_parts(self) -> Vec<TxPart> {
        self.parts
    }

    fn len(&self) -> usize {
        self.parts.iter().map(|p| p.statements.len()).sum()
    }

    pub(crate) fn savepoint(&mut self, name: String) {
        let at = self.len();
        self.savepoints.push((name, at));
    }

    /// What came after the savepoint goes; it stays open.
    pub(crate) fn rollback_to(&mut self, name: &str) {
        if let Some(at) = self.position(name) {
            let mut keep = self.savepoints[at].1;
            self.parts.retain_mut(|p| {
                p.statements.truncate(keep);
                keep -= p.statements.len();
                !p.statements.is_empty()
            });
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

impl TxPart {
    pub(crate) fn script(&self) -> String {
        let Some((last, preceding)) = self.statements.split_last() else {
            return String::new();
        };
        if self.kind == Kind::Printed || !preceding.iter().any(|sql| may_end_in_line_comment(sql)) {
            return self.statements.join(";\n");
        }
        let lexing = self
            .payload
            .as_deref()
            .and_then(SessionImage::decode)
            .map_or(Lexing::LEGACY, |(_, image)| Lexing::verbatim(&image));
        let mut script = String::new();
        for sql in preceding {
            script.push_str(sql);
            // a line comment would swallow the separator without this newline
            if may_end_in_line_comment(sql) && ends_in_line_comment(sql, lexing) {
                script.push('\n');
            }
            script.push_str(";\n");
        }
        script.push_str(last);
        script
    }
}

fn may_end_in_line_comment(sql: &str) -> bool {
    let last_line = sql.rsplit_once('\n').map_or(sql, |(_, last)| last);
    last_line.contains('#') || last_line.contains("--")
}
