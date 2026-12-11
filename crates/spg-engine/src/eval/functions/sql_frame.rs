//! The CONTEXT, and the QUERY with its position, a SQL function's failure
//! carries in PostgreSQL 18.6. A function PostgreSQL tries to inline (one
//! statement, not a set, no SET clause, not SECURITY DEFINER) fails
//! "during inlining" while its body is analysed, and when a body with no
//! FROM is folded for constant arguments; once inlined over a column it
//! names no function at all. Any other function fails at "statement N".

#[cfg(feature = "std")]
extern crate std;

use alloc::string::String;

use spg_storage::{FunctionDef, Value};

use crate::EngineError;
use crate::eval::EvalError;

#[cfg(feature = "std")]
std::thread_local! {
    static CONSTANT_ARGS: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

/// Run `f`, the call of a function whose arguments are all constants when
/// `constant`: inlining folds such a call while planning.
pub(crate) fn with_constant_args<R>(constant: bool, f: impl FnOnce() -> R) -> R {
    #[cfg(feature = "std")]
    {
        CONSTANT_ARGS.with(|c| c.set(constant));
        let r = f();
        CONSTANT_ARGS.with(|c| c.set(false));
        r
    }
    #[cfg(not(feature = "std"))]
    {
        let _ = constant;
        f()
    }
}

/// Whether the call now starting was given constants only; asked once.
fn take_constant_args() -> bool {
    #[cfg(feature = "std")]
    return CONSTANT_ARGS.with(|c| c.replace(false));
    #[cfg(not(feature = "std"))]
    false
}

/// The result of calling `def`, `run`, its error framed.
pub(crate) fn framed(
    def: &FunctionDef,
    args: &[Value<'_>],
    run: impl FnOnce() -> Result<Value<'static>, EvalError>,
) -> Result<Value<'static>, EvalError> {
    let constant = take_constant_args() || args.is_empty();
    run().map_err(|e| frame(def, constant, e))
}

/// `e`, raised by `def`'s body (called with constants only when
/// `constant`), with PostgreSQL's QUERY and CONTEXT.
pub(crate) fn frame(def: &FunctionDef, constant: bool, e: EvalError) -> EvalError {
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
        let inlined = crate::fn_body::several::split(def, crate::fn_body::reading::Path::NONE)
            .is_none()
            && !set
            && def.config.is_empty()
            && !def.security_definer;
        let from = spg_sql::parser::parse_stored_statements(&def.body)
            .ok()
            .and_then(|s| s.into_iter().next())
            .is_some_and(|s| matches!(s, spg_sql::ast::Statement::Select(q) if q.from.is_some()));
        // inlining analyses the body, and folds one with no FROM for its
        // constant arguments; over a column it leaves no function behind
        if inlined && (analysed || !from && constant) {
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

/// A constant argument, as planning folds one: a literal, one cast or
/// negated, arithmetic on them, or an immutable built-in of them.
pub(crate) fn is_constant_arg(e: &spg_sql::ast::Expr) -> bool {
    match e {
        spg_sql::ast::Expr::Literal(_) => true,
        spg_sql::ast::Expr::Cast { expr, .. } | spg_sql::ast::Expr::Unary { expr, .. } => {
            is_constant_arg(expr)
        }
        spg_sql::ast::Expr::Binary { lhs, rhs, .. } => is_constant_arg(lhs) && is_constant_arg(rhs),
        spg_sql::ast::Expr::FunctionCall { name, args, .. } => {
            crate::immutable_fn::is_immutable_builtin(name) && args.iter().all(is_constant_arg)
        }
        _ => false,
    }
}
