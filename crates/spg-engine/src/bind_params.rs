//! A parameter Bind sends as text, read as the type it was declared or
//! deduced to have, as PostgreSQL's Bind reads it: a value its type does
//! not take is refused there, before the statement runs.

use spg_sql::ast::{CastTarget, Expr};
use spg_storage::Value;

use crate::EngineError;
use crate::eval::EvalError;

/// `text` as the built-in type `oid` names; `None` for a type whose value
/// is its text or is read later (the string types, a type made here, an
/// untyped parameter). The error names the parameter as PostgreSQL's
/// context line does. A type whose input reads the session's time zone or
/// DateStyle is read as UTC and month-first here: [`Engine::param_from_text_here`]
/// reads it in a session.
pub fn param_from_text(
    text: &str,
    oid: u32,
    n: usize,
) -> Option<Result<Value<'static>, EngineError>> {
    let target = bind_target(text, oid)?;
    Some(crate::eval::cast_value(Value::text(text), target).map_err(|inner| in_context(inner, n)))
}

/// Whether text for the type `oid` reads differently by session: a timestamptz or timetz
/// without an offset is a wall clock in the session's time zone, and a date's field order
/// follows DateStyle.
pub fn param_reads_session(oid: u32) -> bool {
    matches!(oid, 1082 | 1114 | 1184 | 1266 | 1182 | 1115 | 1185 | 1270)
}

impl crate::Engine {
    /// [`param_from_text`] read in this session, as PostgreSQL's Bind reads a parameter: an
    /// offset-less timestamptz is a wall clock in the time zone in force at Bind.
    pub fn param_from_text_here(
        &self,
        text: &str,
        oid: u32,
        n: usize,
    ) -> Option<Result<Value<'static>, EngineError>> {
        let target = bind_target(text, oid)?;
        let cast = Expr::Cast {
            expr: alloc::boxed::Box::new(Expr::Placeholder(1)),
            target,
        };
        let empty = alloc::vec::Vec::new();
        let one = [Value::text(text)];
        let mut ctx = self.ev_ctx(&empty, None);
        ctx.params = &one;
        let row = spg_storage::Row::new(alloc::vec::Vec::new());
        Some(crate::eval::eval_expr(&cast, &row, &ctx).map_err(|inner| in_context(inner, n)))
    }
}

/// The cast Bind reads `text` of type `oid` through, `None` where it leaves the text as it is.
fn bind_target(text: &str, oid: u32) -> Option<CastTarget> {
    if matches!(oid, 0 | 19 | 25 | 705 | 1042 | 1043) || oid >= 16384 {
        return None;
    }
    // a word that means a moment (`now`, `today`) is read when the
    // statement runs, against its clock and time zone
    let word = text.trim().to_ascii_lowercase();
    if matches!(word.as_str(), "now" | "today" | "tomorrow" | "yesterday") {
        return None;
    }
    // read as `'text'::type` reads it, the type's own input rules
    let oid = i64::from(oid);
    match crate::conversions::regtype_oid_to_name(oid) {
        Some(name) => target_of(name),
        None => {
            crate::conversions::array_oid_element(oid)?;
            target_of(&crate::conversions::regtype_oid_to_name_owned(oid)?)
        }
    }
}

fn in_context(inner: EvalError, n: usize) -> EngineError {
    EngineError::Eval(EvalError::InContext {
        inner: alloc::boxed::Box::new(inner),
        context: alloc::format!("unnamed portal parameter ${n} = '...'"),
    })
}

/// The cast `'x'::name` makes, as the parser spells it: the common types
/// directly, Bind reading one for every parameter of every execution.
pub(crate) fn target_of(name: &str) -> Option<CastTarget> {
    use CastTarget as C;
    Some(match name {
        "integer" => C::Int,
        "bigint" => C::BigInt,
        "double precision" => C::Float,
        "boolean" => C::Bool,
        "date" => C::Date,
        "timestamp without time zone" => C::Timestamp,
        "timestamp with time zone" => C::Timestamptz,
        "interval" => C::Interval,
        "json" => C::Json,
        "jsonb" => C::Jsonb,
        "uuid" => C::Uuid,
        "bytea" => C::Bytea,
        _ => match spg_sql::parser::parse_expression(&alloc::format!("NULL::{name}")).ok()? {
            spg_sql::ast::Expr::Cast { target, .. } => target,
            _ => return None,
        },
    })
}
