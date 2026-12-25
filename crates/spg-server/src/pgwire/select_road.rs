//! Where a prepared SELECT runs: the streaming executor only reads, and an
//! account of the `readonly` tier writes nothing whatever it was granted.

use spg_engine::eval::EvalError;
use spg_engine::{CancelToken, Engine, EngineError, QueryResult};
use spg_sql::ast::Statement;
use spg_sql::tx_control::{head_word, words};
use spg_storage::Value;

use super::{PreparedStmt, bound_text};

/// Does the text of `stmt` say that it writes or locks rows? One that calls
/// a function that writes says so only when it runs.
pub(super) fn says_it_writes(stmt: &PreparedStmt) -> bool {
    let Statement::Select(s) = &stmt.ast else {
        return true;
    };
    stmt.mutating_call || s.ctes.iter().any(|c| c.body.is_modifying()) || wants_row_locks(&stmt.sql)
}

/// Does a SELECT's text ask for row locks, itself or in a subquery: `FOR
/// UPDATE` and its kin, whatever white space or comment is between the words?
pub(super) fn wants_row_locks(sql: &str) -> bool {
    let word = |c: Option<&u8>| c.is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_');
    let b = sql.as_bytes();
    (0..b.len().saturating_sub(3)).any(|i| {
        b[i..i + 3].eq_ignore_ascii_case(b"for")
            && !word(b.get(i + 3))
            && (i == 0 || !word(b.get(i - 1)))
            && {
                let mut after = words(&sql[i + 3..]);
                let mut next = |w: &str| after.next().is_some_and(|x| x.eq_ignore_ascii_case(w));
                match head_word(&sql[i + 3..]).to_ascii_lowercase().as_str() {
                    "update" | "share" => true,
                    "no" => next("no") && next("key") && next("update"),
                    "key" => next("key") && next("share"),
                    _ => false,
                }
            }
    })
}

/// Does a SELECT that failed with `e` on the streaming executor run again
/// where it can write? After it sent a row only a call that writes does:
/// any other error stands, behind the rows the client gets.
pub(super) fn runs_again(e: &EngineError, sent_rows: bool) -> bool {
    matches!(e, EngineError::Eval(EvalError::WritingCall { .. }))
        || (!sent_rows && Engine::streamed_error_runs_again(e))
}

/// Does `stmt`, which runs again after `e`, write: it calls a function that
/// does, or by its own name one whose effect the log keeps? The text as
/// printed says so however the client spaced or quoted it.
pub(super) fn wrote(e: &EngineError, stmt: &PreparedStmt) -> bool {
    matches!(e, EngineError::Eval(EvalError::WritingCall { .. }))
        || crate::rows_are_logged(&stmt.ast.to_string())
}

/// `stmt`, which the engine sent back because it may write, as the simple
/// protocol runs a SELECT of such an account: on the executor that reads,
/// which refuses a function that writes.
pub(super) fn read_only(
    engine: &Engine,
    stmt: &PreparedStmt,
    params: &[Value<'static>],
    cancel: CancelToken<'_>,
) -> Result<QueryResult, EngineError> {
    let r = if params.is_empty() {
        engine.execute_readonly_with_cancel(&stmt.sql, cancel)
    } else {
        let text = bound_text(stmt.ast.clone(), params, &stmt.bind_oids)?;
        engine.execute_readonly_with_cancel(&text, cancel)
    };
    match r {
        // never sent on to where it could write
        Err(EngineError::NeedsWriteSection) => Err(EngineError::Unsupported(
            "permission denied: readonly role".into(),
        )),
        r => r,
    }
}
