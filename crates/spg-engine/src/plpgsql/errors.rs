//! How a failure inside a plpgsql body reaches its caller: as the error
//! itself, with its own SQLSTATE and message and no wrapping around them.

mod reg_literal;

use alloc::borrow::Cow;

use crate::eval::EvalError;
use crate::triggers::TriggerError;
use crate::{EngineError, stmt_deadline};

/// A statement of the body failed with `e`. `message` keeps its DETAIL
/// and HINT lines, and the table a violation names, which a handler's
/// TABLE_NAME reads; SQLERRM and the wire show the primary message alone.
pub(crate) fn sql_error(function: &str, e: &EngineError) -> TriggerError {
    // a call that writes stays one, for a caller that can run it
    if let EngineError::Eval(cause) = e
        && crate::writing_calls::is_writing_call_error(cause)
    {
        return TriggerError::EvalFailed {
            function: function.into(),
            cause: cause.clone(),
        };
    }
    let (sqlstate, message) = match e {
        EngineError::Cancelled if stmt_deadline::timed_out() => stmt_deadline::caught(),
        EngineError::LockWouldBlock | EngineError::Cancelled => (
            Cow::Borrowed(crate::triggers::INTERNAL_WAIT_SQLSTATE),
            alloc::format!("{e}"),
        ),
        other => {
            let (sqlstate, message) = crate::sqlstate::error_to_wire(other);
            (sqlstate, without_parse_prefix(other, message))
        }
    };
    TriggerError::Sql {
        function: function.into(),
        sqlstate,
        message,
    }
}

/// `message` of `e` without the `parse: ` its Display adds, which SQLERRM
/// and MESSAGE_TEXT do not show; a raised message keeps whatever it says.
fn without_parse_prefix(e: &EngineError, message: alloc::string::String) -> alloc::string::String {
    fn parsed(e: &EngineError) -> bool {
        match e.innermost() {
            EngineError::Parse(_) => true,
            EngineError::Hinted { inner, .. } => parsed(inner),
            _ => false,
        }
    }
    if !parsed(e) {
        return message;
    }
    let m = message.strip_prefix("parse: ").unwrap_or(&message);
    alloc::string::String::from(m.strip_prefix("lex: ").unwrap_or(m))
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

/// The error a function call answers when a query of its body failed with `e`: its SQLSTATE and
/// message, without a position, which would point into the body rather than the caller's statement.
/// A write the body reached passes through, for the caller to run it, and so does a wait.
pub(crate) fn engine_to_eval(e: EngineError) -> EvalError {
    match e {
        EngineError::Eval(inner @ EvalError::WritingCall { .. }) => inner,
        // the host runs the statement again
        EngineError::LockWouldBlock => EvalError::LockWouldBlock,
        other => {
            let (sqlstate, message) = crate::sqlstate::error_to_wire(&other);
            let message = without_parse_prefix(&other, message);
            EvalError::Raised { sqlstate, message }
        }
    }
}

/// The word after `at` in a CONTEXT line for an SQL statement of a body.
pub(crate) fn embedded_kind(stmt: &spg_sql::ast::Statement) -> &'static str {
    use spg_sql::ast::Statement as S;
    match stmt {
        S::Call { .. } => "CALL",
        S::Commit | S::CommitAndChain => "COMMIT",
        S::Rollback | S::RollbackAndChain => "ROLLBACK",
        _ => "SQL statement",
    }
}

/// PG's refusal of a transaction command a body runs; a `live` body's
/// COMMIT or ROLLBACK is the engine's to judge.
pub(crate) fn refused_transaction_command(
    stmt: &spg_sql::ast::Statement,
    live: bool,
) -> Option<(&'static str, &'static str)> {
    use spg_sql::ast::Statement as S;
    match stmt {
        S::Commit | S::Rollback if !live => Some(("2D000", "invalid transaction termination")),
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
    let (code, msg) = crate::sqlstate::error_to_wire(&EngineError::Eval(inner.clone()));
    if quoted_as_query(&code, trace.at.get().1) || msg.contains(crate::error_fields::QUERY) {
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
    let (code, full) = crate::sqlstate::error_to_wire(&EngineError::Eval(e.clone()));
    let queries = crate::triggers::context_text::queries(stmt);
    let e = match query_suffix(&code, &full, &queries) {
        Some(q) => EvalError::Raised {
            sqlstate: code,
            message: full + &q,
        },
        None => e,
    };
    with_frame(e, &trace)
}

/// The CONTEXT lines of the routines a body's failure came up through, innermost first.
pub(crate) fn inner_context(e: &TriggerError) -> Option<alloc::string::String> {
    match e {
        TriggerError::EvalFailed { cause, .. } => split_context(cause.clone()).1,
        TriggerError::Sql { message, .. } => message
            .split_once("\nCONTEXT:  ")
            .map(|(_, c)| alloc::string::String::from(c)),
        _ => None,
    }
}

/// Where in `query` PostgreSQL points an error it raises while parsing
/// it: the name it could not resolve, or the literal that does not read
/// as its type. `None` for any other error, raised with no position.
fn internal_position(code: &str, main: &str, query: &str) -> Option<usize> {
    use spg_sql::parser::{identifier_position, relation_name_position, string_literal_position};
    const PG: spg_sql::lexer::Dialect = spg_sql::lexer::Dialect::PG;
    let quoted = main.split('"').nth(1);
    match code {
        "42703" => {
            let bare = main
                .strip_prefix("column ")
                .and_then(|r| r.split_whitespace().next());
            identifier_position(query, PG, quoted.or(bare)?)
        }
        "42P01" => relation_name_position(query, PG, quoted?),
        "42883" => {
            let called = ["function ", "procedure "]
                .iter()
                .find_map(|w| main.strip_prefix(w));
            identifier_position(query, PG, called?.split('(').next()?)
        }
        // a reference written bare: not a qualified one's column, an alias,
        // a name in an INSERT's column list or a column an UPDATE sets
        "42702" => {
            use spg_sql::lexer::Token;
            let name = quoted?;
            let (tokens, offsets) = spg_sql::lexer::tokenize_stored_with_offsets(query).ok()?;
            let mut list = false;
            let i = (0..tokens.len()).find(|&i| {
                let before = |k: usize| i.checked_sub(k).and_then(|j| tokens.get(j));
                list = match tokens[i] {
                    Token::LParen => matches!(before(2), Some(Token::Into)),
                    Token::RParen => false,
                    _ => list,
                };
                let set = matches!(before(1), Some(Token::Ident(w)) if w.eq_ignore_ascii_case("set"));
                let assigned = (set || matches!(before(1), Some(Token::Comma)))
                    && tokens.get(i + 1) == Some(&Token::Eq);
                matches!(&tokens[i], Token::Ident(n) | Token::QuotedIdent(n) if n.eq_ignore_ascii_case(name))
                    && !list
                    && !assigned
                    && !matches!(before(1), Some(Token::Dot | Token::As))
            })?;
            Some(query[..*offsets.get(i)?].chars().count() + 1)
        }
        "42P02" => {
            let n: u16 = main.strip_prefix("there is no parameter $")?.parse().ok()?;
            let (tokens, offsets) = spg_sql::lexer::tokenize_stored_with_offsets(query).ok()?;
            let i = tokens
                .iter()
                .position(|t| *t == spg_sql::lexer::Token::Placeholder(n))?;
            Some(query[..*offsets.get(i)?].chars().count() + 1)
        }
        "22P02" if main.starts_with("invalid input syntax for type ") => {
            string_literal_position(query, PG, quoted?)
        }
        // a reg* name that does not parse: `'a b'::regclass`, `'a.b.c.d'::regclass`
        "42602" | "42601" if reg_literal::refused(main) => reg_literal::position(query),
        _ => None,
    }
}

/// The QUERY an error with `code` and text `full` carries when PG raises it while parsing one of
/// `queries`; `None` when it carries one already or came up from a routine the statement called.
pub(crate) fn query_suffix(
    code: &str,
    full: &str,
    queries: &[alloc::string::String],
) -> Option<alloc::string::String> {
    use crate::error_fields::{NAMED, QUERY};
    if full.contains(QUERY) || full.contains("\nCONTEXT:  ") {
        return None;
    }
    let main = crate::error_fields::take_named(full.lines().next()?).0;
    queries.iter().find_map(|q| {
        let at = internal_position(code, main, q)?;
        Some(alloc::format!("{QUERY}{at}{NAMED}{q}"))
    })
}

/// `e`, raised converting `def`'s return value to its declared type, with
/// the CONTEXT PostgreSQL gives it.
pub(crate) fn casting_return(def: &spg_storage::FunctionDef, e: EvalError) -> EvalError {
    let routine = crate::plpgsql::routine_label(def);
    EvalError::InContext {
        inner: alloc::boxed::Box::new(e),
        context: alloc::format!(
            "PL/pgSQL function {routine} while casting return value to function's return type"
        ),
    }
}

/// The same for a PL/pgSQL function; a SQL function's value that does not
/// convert is NULL, a body PG would have refused when it was created.
pub(crate) fn casting_return_of(
    plpgsql: bool,
    def: &spg_storage::FunctionDef,
    e: EvalError,
) -> Result<spg_storage::Value<'static>, EvalError> {
    if plpgsql {
        Err(casting_return(def, e))
    } else {
        Ok(spg_storage::Value::Null)
    }
}

/// The QUERY [`query_suffix`] gave `e`, if any.
pub(crate) fn query_of(e: &TriggerError) -> Option<&str> {
    let message = match e {
        TriggerError::Sql { message, .. }
        | TriggerError::EvalFailed {
            cause: EvalError::Raised { message, .. },
            ..
        } => message,
        _ => return None,
    };
    message
        .find(crate::error_fields::QUERY)
        .map(|at| &message[at..])
}

/// Whether PG reports an error with `code`, in a statement of `kind`, as a QUERY rather than a
/// CONTEXT line quoting it: one of analysing the statement (class 42, but for a privilege, which is
/// checked as it runs), or a literal that does not read as an assignment's type.
pub(crate) fn quoted_as_query(code: &str, kind: &str) -> bool {
    (code.starts_with("42") && code != "42501") || (code == "22P02" && kind == "assignment")
}
