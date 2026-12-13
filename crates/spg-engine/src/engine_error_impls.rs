//! How an `EngineError` prints, and the errors that convert into one.

use core::fmt;

use spg_sql::parser::ParseError;
use spg_storage::StorageError;

use crate::EngineError;
use crate::eval::EvalError;

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::At { inner, .. }
            | Self::Located { inner, .. }
            | Self::Unlocated { inner }
            | Self::OnTable { inner, .. } => inner.fmt(f),
            Self::Hinted { hint, inner } => write!(f, "{inner}\n{hint}"),
            Self::Parse(e) => write!(f, "parse: {e}"),
            Self::Storage(e) => write!(f, "storage: {e}"),
            Self::Eval(e) => write!(f, "eval: {e}"),
            Self::Unsupported(s) => write!(f, "unsupported: {s}"),
            Self::TransactionAlreadyOpen => f.write_str("a transaction is already open"),
            Self::NoActiveTransaction => f.write_str("no active transaction"),
            Self::LockWouldBlock => f.write_str("row is locked by another transaction"),
            Self::DeferrableWouldBlock => {
                f.write_str("deferrable transaction is waiting for a safe snapshot")
            }
            Self::LockDeadlock => f.write_str("deadlock detected"),
            Self::InFailedTransaction => f.write_str(
                "current transaction is aborted, commands ignored until end of transaction block",
            ),
            Self::CardinalityViolation => {
                f.write_str("more than one row returned by a subquery used as an expression")
            }
            Self::SerializationFailure(detail) => {
                // a detail already in PG's words (40001 has two) passes through
                if detail.starts_with("could not serialize access") {
                    f.write_str(detail)
                } else {
                    write!(
                        f,
                        "could not serialize access due to concurrent update: {detail}"
                    )
                }
            }
            Self::WriteRequired => {
                f.write_str("statement requires a write lock (use execute, not execute_readonly)")
            }
            Self::RowLimitExceeded(n) => {
                write!(f, "query exceeded max_query_rows={n}")
            }
            Self::QueryBytesExceeded(n) => {
                write!(
                    f,
                    "query materialisation exceeded max_query_bytes={n} (set SPG_MAX_QUERY_BYTES to raise, 0 to disable)"
                )
            }
            Self::Cancelled => f.write_str("query cancelled (timeout or client request)"),
            Self::UnknownThreadId(id) => write!(f, "Unknown thread id: {id}"),
            Self::NotThreadOwner(id) => write!(f, "You are not owner of thread {id}"),
            Self::ConnectionKilled => f.write_str("Connection was killed"),
            Self::Internal(s) => write!(f, "internal error: {s}"),
            Self::NeedsWriteSection => {
                write!(f, "the statement must run with the database held alone")
            }
            Self::NeedsRowSection(tables) => {
                write!(
                    f,
                    "the statement must run with {} latched",
                    tables.join(", ")
                )
            }
            Self::Raised { message, .. } => f.write_str(message),
        }
    }
}

impl From<ParseError> for EngineError {
    fn from(e: ParseError) -> Self {
        Self::Parse(e)
    }
}
impl From<StorageError> for EngineError {
    fn from(e: StorageError) -> Self {
        Self::Storage(e)
    }
}
impl EngineError {
    /// A wait an advisory lock asked for, however deep in a routine it was
    /// raised, as the wait the host retries on.
    pub(crate) fn surfacing_lock_wait(self) -> Self {
        fn waits(e: &EvalError) -> bool {
            match e {
                EvalError::LockWouldBlock => true,
                EvalError::Raised { sqlstate, .. } => {
                    sqlstate == crate::triggers::INTERNAL_WAIT_SQLSTATE
                }
                EvalError::InContext { inner, .. } => waits(inner),
                _ => false,
            }
        }
        match &self {
            Self::Eval(e) if waits(e) => Self::LockWouldBlock,
            _ => self,
        }
    }
}

impl From<EvalError> for EngineError {
    fn from(e: EvalError) -> Self {
        Self::Eval(e)
    }
}

impl EngineError {
    /// The statement token this error points at, when it points at one. The
    /// host maps it to a character offset on the cold error path, by re-tokenizing.
    #[must_use]
    pub fn error_token(&self) -> Option<usize> {
        match self {
            Self::Eval(
                EvalError::ColumnNotFound { token, .. }
                | EvalError::QualifiedColumnNotFound { token, .. }
                | EvalError::UnknownQualifier { token, .. }
                | EvalError::UngroupedOuterColumn { token, .. }
                // 9.0.0 — a predicate that is not boolean points where it
                // starts, as PostgreSQL's caret does (measured on 18.6 for a
                // column, a qualified column, a cast and a bare literal).
                | EvalError::NotBoolean { token, .. },
            ) => token.index(),
            Self::At { token, inner } => token.index().or_else(|| inner.error_token()),
            Self::OnTable { inner, .. } | Self::Hinted { inner, .. } => inner.error_token(),
            _ => None,
        }
    }
}
