//! The CONTEXT, and the QUERY with its position, a SQL function's failure
//! carries in PostgreSQL 18.6. A function PostgreSQL tries to inline (one
//! statement, not a set, no SET clause, not SECURITY DEFINER) fails
//! "during inlining" while its body is analysed, and when a body with no
//! FROM is folded for constant arguments; once inlined over a column it
//! names no function at all. Any other function fails at "statement N".

use alloc::string::String;

use spg_storage::{FunctionDef, Value};

use crate::EngineError;
use crate::eval::EvalError;

/// `r`, the result of calling `def` with `args`, its error framed.
pub(crate) fn framed(
    def: &FunctionDef,
    args: &[Value<'_>],
    r: Result<Value<'static>, EvalError>,
) -> Result<Value<'static>, EvalError> {
    r.map_err(|e| frame(def, args.is_empty(), e))
}

/// `e`, raised by `def`'s body (called with no arguments when `no_args`),
/// with PostgreSQL's QUERY and CONTEXT.
pub(crate) fn frame(def: &FunctionDef, no_args: bool, e: EvalError) -> EvalError {
    if !def.language.eq_ignore_ascii_case("sql") || matches!(e, EvalError::WritingCall { .. }) {
        return e;
    }
    let own = alloc::format!("SQL function \"{}\"", def.bare_name());
    // the frames below this call's, and this call's own when a statement of
    // several said which it was
    let (inner, below) = crate::plpgsql::errors::split_context(e);
    let (below, said) = match below {
        Some(c) if c.starts_with(&own) => (None, Some(c)),
        Some(c) => match c.split_once(&alloc::format!("\n{own}")) {
            Some((b, mine)) => (Some(String::from(b)), Some(alloc::format!("{own}{mine}"))),
            None => (Some(c), None),
        },
        None => (None, None),
    };
    let (code, full) = crate::sqlstate::error_to_wire(&EngineError::Eval(inner.clone()));
    let body = String::from(def.body.trim());
    // a query a nested routine failed in is that routine's to quote
    let query = below
        .is_none()
        .then(|| crate::plpgsql::errors::query_suffix(&code, &full, &[body]))
        .flatten();
    // a failure the analysis finds is placed in the body's text
    let analysed = query.is_some();
    let inner = match query {
        Some(q) => EvalError::Raised {
            sqlstate: code,
            message: full + &q,
        },
        None => inner,
    };
    let context = said.or_else(|| {
        let returns = def.returns.trim().to_ascii_uppercase();
        let set = returns.starts_with("SETOF") || returns.starts_with("TABLE");
        let inlined = crate::fn_body::several::split(def).is_none()
            && !set
            && def.config.is_empty()
            && !def.security_definer;
        let from = spg_sql::parser::parse_statements(&def.body)
            .ok()
            .and_then(|s| s.into_iter().next())
            .is_some_and(|s| matches!(s, spg_sql::ast::Statement::Select(q) if q.from.is_some()));
        // inlining analyses the body, and folds one with no FROM for its
        // constant arguments; over a column it leaves no function behind
        if inlined && (analysed || !from && no_args) {
            Some(alloc::format!("{own} during inlining"))
        } else if inlined && !from {
            None
        } else {
            Some(alloc::format!("{own} statement 1"))
        }
    });
    let context = match (below, context) {
        (Some(b), Some(c)) => Some(alloc::format!("{b}\n{c}")),
        (b, c) => b.or(c),
    };
    match context {
        Some(context) => EvalError::InContext {
            inner: alloc::boxed::Box::new(inner),
            context,
        },
        None => inner,
    }
}
