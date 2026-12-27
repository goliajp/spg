//! Errors returned by the engine and how they print.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use spg_sql::parser::ParseError;
use spg_storage::StorageError;

use crate::eval::EvalError;

/// All errors the engine can return; a new variant is not a breaking change.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum EngineError {
    Parse(ParseError),
    Storage(StorageError),
    Eval(EvalError),
    /// Front-end accepted a construct that the v0.x executor doesn't support.
    Unsupported(String),
    /// MySQL refused access to a specific column.
    MysqlColumnDenied(String),
    /// The inner error at the token PostgreSQL points at, when the message
    /// does not name it (`ADD CONSTRAINT c UNIQUE USING INDEX i`)
    At {
        token: spg_sql::ast::SrcToken,
        inner: alloc::boxed::Box<EngineError>,
    },
    /// The same, for an error about one value the statement writes.
    Located {
        at: spg_sql::element_position::Element,
        inner: alloc::boxed::Box<EngineError>,
    },
    /// An error whose expression belongs to the catalog, outside the client's SQL.
    Unlocated {
        inner: alloc::boxed::Box<EngineError>,
    },
    /// A constraint violation, with the key of the table it is reported on.
    OnTable {
        table: String,
        inner: alloc::boxed::Box<EngineError>,
    },
    /// The inner error, with a `HINT:` or `DETAIL:` line after its message.
    Hinted {
        hint: String,
        inner: alloc::boxed::Box<EngineError>,
    },
    /// `BEGIN` while another transaction is already open.
    TransactionAlreadyOpen,
    /// `COMMIT` / `ROLLBACK` with no active transaction.
    NoActiveTransaction,
    /// A statement other than COMMIT / ROLLBACK / ROLLBACK TO SAVEPOINT after
    /// an earlier one in the same transaction failed: PG rejects everything
    /// until the transaction ends (25P02), so no partial work slips through.
    InFailedTransaction,
    /// A row lock another transaction holds, with the policy `Wait`: the
    /// server retries outside the engine lock, where waiting stops no one.
    /// Who gets it runs the statement again or calls
    /// `Engine::abort_after_failed_wait`; the notices raised so far are not
    /// in `Engine::take_notices` before that.
    LockWouldBlock,
    /// A `SERIALIZABLE READ ONLY DEFERRABLE` transaction waits for every
    /// concurrent serializable writer; as with `LockWouldBlock` the host
    /// retries outside the engine lock. `statement_timeout` cancels it.
    DeferrableWouldBlock,
    /// Granting the wait would close a wait-for cycle (PG's 40P01).
    LockDeadlock,
    /// A scalar or row subquery returned more than one row (21000).
    CardinalityViolation,
    /// A REPEATABLE READ / SERIALIZABLE commit met a concurrent committed writer that changed a
    /// row this transaction wrote, or took a unique key it inserted: PG's 40001, which the client
    /// retries. The failing COMMIT rolls the transaction back, like PG.
    SerializationFailure(String),
    /// v4.0 sentinel: `execute_readonly` got a statement that mutates engine state (INSERT / CREATE
    /// / BEGIN / COMMIT / …). The caller should retake the write lock and dispatch through
    /// `execute(&mut self)` instead.
    WriteRequired,
    /// v4.2: a SELECT would have returned more rows than the
    /// configured `max_query_rows` cap. Carries the cap.
    RowLimitExceeded(usize),
    /// A SELECT's materialised rows would pass `max_query_bytes` (the cap):
    /// bytes, since one row can be a multi-MB body.
    QueryBytesExceeded(usize),
    /// The host set the cancel flag mid-statement; its partial work is discarded.
    Cancelled,
    /// MySQL `KILL <id>` naming an id no live connection carries (1094).
    UnknownThreadId(u32),
    /// MySQL `KILL <id>` of another account's thread, without the privilege (1095).
    NotThreadOwner(u32),
    /// MySQL `KILL <own id>`: the connection is killed and told so (1927, 70100).
    ConnectionKilled,
    /// A panic caught at the `execute_*` boundary: the transaction's
    /// shadow was discarded and the engine left consistent. Under a
    /// `panic = "abort"` profile the process aborts before this exists.
    Internal(String),
    /// 9.2.0 — the statement writes the committed database (a sequence, a
    /// trigger, a user function, DDL…) and was started in a read section,
    /// where it may not. It did nothing; run it again in a write section
    /// (`Engine::enter_write`). A host that never detaches its engine's world never sees this.
    NeedsWriteSection,
    /// 9.2.0 (N4) — the statement writes only rows of these tables
    /// (catalog keys), stamped with its transaction's version, and was
    /// started in a read section. It did nothing; run it again in a row
    /// section over them (`Engine::enter_rows`), or in a write section.
    NeedsRowSection(Vec<String>),
    /// 8.0.3 — an error a PL/pgSQL block raised and no handler caught,
    /// with the SQLSTATE PG gives it: `P0001` for `RAISE EXCEPTION`, or the code of whatever the
    /// block's statement failed with. It used to reach clients as `42000` and `DO: trigger function
    /// "DO": RAISE EXCEPTION "boom"`, where PG sends `P0001` and `boom`.
    Raised {
        /// 9.0.0 — owned, because `RAISE … SQLSTATE '<code>'` lets the
        /// block choose one and PostgreSQL echoes whatever it wrote.
        sqlstate: alloc::borrow::Cow<'static, str>,
        message: String,
    },
}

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
            Self::Unsupported(s) | Self::MysqlColumnDenied(s) => write!(f, "unsupported: {s}"),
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
