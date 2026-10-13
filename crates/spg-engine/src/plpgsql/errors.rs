//! How a failure inside a plpgsql body reaches its caller: as the error
//! itself, with its own SQLSTATE and message and no wrapping around them.

use alloc::borrow::Cow;

use crate::EngineError;
use crate::eval::EvalError;
use crate::triggers::TriggerError;

/// A statement of the body failed with `e`. `message` keeps its DETAIL
/// and HINT lines, and the table a violation names, which a handler's
/// TABLE_NAME reads; SQLERRM and the wire show the primary message alone.
pub(crate) fn sql_error(function: &str, e: &EngineError) -> TriggerError {
    let (sqlstate, message) = match e {
        EngineError::LockWouldBlock | EngineError::Cancelled => (
            Cow::Borrowed(crate::triggers::INTERNAL_WAIT_SQLSTATE),
            alloc::format!("{e}"),
        ),
        other => crate::sqlstate::error_to_wire(other),
    };
    TriggerError::Sql {
        function: function.into(),
        sqlstate,
        message,
    }
}

/// The error a function call answers when its body failed with `e`.
pub(crate) fn into_eval_error(e: TriggerError) -> EvalError {
    match e {
        TriggerError::EvalFailed { cause, .. } => cause,
        TriggerError::RaiseException {
            message, sqlstate, ..
        } => EvalError::Raised {
            // PG's default for a RAISE EXCEPTION that names no code
            sqlstate: sqlstate.map_or(Cow::Borrowed("P0001"), Into::into),
            message,
        },
        TriggerError::Sql {
            sqlstate, message, ..
        } => EvalError::Raised { sqlstate, message },
        other => EvalError::TypeMismatch {
            detail: alloc::format!("{other}"),
        },
    }
}

/// The error a function call answers when a query of its body failed with
/// `e`: its SQLSTATE and message, without a position, which would point
/// into the body rather than the caller's statement. A write the body
/// reached passes through, for the caller to run it.
pub(crate) fn engine_to_eval(e: EngineError) -> EvalError {
    match e {
        EngineError::Eval(inner @ EvalError::WritingCall { .. }) => inner,
        other => {
            let (sqlstate, message) = crate::sqlstate::error_to_wire(&other);
            EvalError::Raised { sqlstate, message }
        }
    }
}

/// The word after `at` in a CONTEXT line for an SQL statement of a body.
pub(crate) fn embedded_kind(stmt: &spg_sql::ast::Statement) -> &'static str {
    use spg_sql::ast::Statement as S;
    match stmt {
        S::Call { .. } => "CALL",
        S::Commit => "COMMIT",
        S::Rollback => "ROLLBACK",
        _ => "SQL statement",
    }
}

/// PG's refusal of a transaction command a body runs. A COMMIT or ROLLBACK
/// is refused as from a function called inside a transaction.
pub(crate) fn refused_transaction_command(
    stmt: &spg_sql::ast::Statement,
) -> Option<(&'static str, &'static str)> {
    use spg_sql::ast::Statement as S;
    match stmt {
        S::Commit | S::Rollback => Some(("2D000", "invalid transaction termination")),
        S::Begin(_) | S::Savepoint(_) | S::ReleaseSavepoint(_) | S::RollbackToSavepoint(_) => {
            Some(("0A000", "unsupported transaction command in PL/pgSQL"))
        }
        _ => None,
    }
}

/// `e` and the CONTEXT lines it carries, apart: as a wrapped error, or in
/// a message a statement's failure was turned into.
pub(crate) fn split_context(e: EvalError) -> (EvalError, Option<alloc::string::String>) {
    match e {
        EvalError::InContext { inner, context } => (*inner, Some(context)),
        EvalError::Raised { sqlstate, message } => match message.split_once("\nCONTEXT:  ") {
            Some((m, c)) => (
                EvalError::Raised {
                    sqlstate,
                    message: m.into(),
                },
                Some(c.into()),
            ),
            None => (EvalError::Raised { sqlstate, message }, None),
        },
        other => (other, None),
    }
}

/// `e`, raised in a routine whose walk `trace` followed, with that
/// routine's CONTEXT line after any the error carries already.
pub(crate) fn with_frame(e: EvalError, trace: &crate::triggers::Trace<'_>) -> EvalError {
    if trace.at.get().0 == 0 {
        return e;
    }
    let (inner, before) = split_context(e);
    let code = crate::sqlstate::error_to_wire(&EngineError::Eval(inner.clone())).0;
    if quoted_as_query(&code, trace.at.get().1) {
        *trace.text.borrow_mut() = None;
    }
    let frame = trace.context();
    let context = before.map_or_else(|| frame.clone(), |b| alloc::format!("{b}\n{frame}"));
    EvalError::InContext {
        inner: alloc::boxed::Box::new(inner),
        context,
    }
}

/// `e`, raised by `def`'s body of one `RETURN <expr>`, which runs as an
/// expression with no interpreter, with the CONTEXT the interpreter gives.
pub(crate) fn single_return_frame(def: &spg_storage::FunctionDef, e: EvalError) -> EvalError {
    let Ok(block) = spg_sql::parse_function_body(def.body.trim_end()) else {
        return e;
    };
    let Some(stmt) = block.statements.first() else {
        return e;
    };
    let label = crate::plpgsql::routine_label(def);
    let trace = crate::triggers::Trace::new(&label);
    trace.note(stmt);
    with_frame(e, &trace)
}

/// The CONTEXT lines of the routines a body's failure came up through,
/// innermost first.
pub(crate) fn inner_context(e: &TriggerError) -> Option<alloc::string::String> {
    match e {
        TriggerError::EvalFailed { cause, .. } => split_context(cause.clone()).1,
        TriggerError::Sql { message, .. } => message
            .split_once("\nCONTEXT:  ")
            .map(|(_, c)| alloc::string::String::from(c)),
        _ => None,
    }
}

/// Whether PG reports an error with `code`, in a statement of `kind`, as
/// a QUERY rather than a CONTEXT line quoting it: one of analysing the
/// statement (class 42, but for a privilege, which is checked as it runs),
/// or a literal that does not read as an assignment's type.
pub(crate) fn quoted_as_query(code: &str, kind: &str) -> bool {
    (code.starts_with("42") && code != "42501") || (code == "22P02" && kind == "assignment")
}
