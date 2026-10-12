//! How a failure inside a plpgsql body reaches its caller: as the error
//! itself, with its own SQLSTATE and message and no wrapping around them.

use alloc::borrow::Cow;

use crate::EngineError;
use crate::eval::EvalError;
use crate::triggers::TriggerError;

/// A statement of the body failed with `e`. `message` keeps its DETAIL
/// and HINT lines; SQLERRM shows the primary message alone.
pub(crate) fn sql_error(function: &str, e: &EngineError) -> TriggerError {
    let (sqlstate, message) = match e {
        EngineError::LockWouldBlock | EngineError::Cancelled => (
            Cow::Borrowed(crate::triggers::INTERNAL_WAIT_SQLSTATE),
            alloc::format!("{e}"),
        ),
        other => {
            let (code, full) = crate::sqlstate::error_to_wire(other);
            let (main, _, _) = crate::sqlstate::split_detail_and_hint(&full);
            let rest = &full[main.len()..];
            let main = crate::sqlstate::without_table_suffix(&code, main);
            (code, alloc::format!("{main}{rest}"))
        }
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
