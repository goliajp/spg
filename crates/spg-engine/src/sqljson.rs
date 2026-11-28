//! `JSON_EXISTS`, `JSON_VALUE` and `JSON_QUERY`, as PostgreSQL 18.6 runs
//! them: the path over the context item, its items read by the function's
//! rules (one scalar for JSON_VALUE, one item or a wrapped array for
//! JSON_QUERY), the result read as the RETURNING type by that type's input
//! function, and an empty result or an error answered by the behavior the
//! call names. An error the path raises while it runs, or the coercion of
//! its result, falls to ON ERROR; a malformed path, an unknown variable and
//! a DEFAULT that cannot be read as the type are raised.

use alloc::borrow::Cow;
use alloc::string::String;

use spg_sql::ast::{CastTarget, Expr, Literal};
use spg_storage::{Row, Value};

use crate::eval::{EvalContext, EvalError, eval_expr};

mod column;
mod read;
mod refused;
mod targets;
pub(crate) use column::{ColumnSpec, check_column_defaults};
pub(crate) use refused::refused;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Exists,
    Value,
    Query,
}

fn raised(sqlstate: &'static str, message: &str) -> EvalError {
    EvalError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message: String::from(message),
    }
}

fn keyword(e: &Expr) -> &str {
    match e {
        Expr::Literal(Literal::String(s)) => s,
        _ => "",
    }
}

/// The value of `name(args…)` where it is one of the three calls.
pub(crate) fn answer(
    name: &str,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let kind = match name {
        "__json_exists" => Kind::Exists,
        "__json_value" => Kind::Value,
        "__json_query" => Kind::Query,
        _ => return None,
    };
    Some(Call::of(kind, args).and_then(|c| c.run(row, ctx)))
}

struct Call<'a> {
    kind: Kind,
    item: &'a Expr,
    path: &'a Expr,
    target: CastTarget,
    wrapper: &'a str,
    omit_quotes: bool,
    on_empty: (&'a str, &'a Expr),
    on_error: (&'a str, &'a Expr),
    passing: &'a [Expr],
    /// The JSON_TABLE column read, which its errors name.
    column: Option<&'a str>,
}

impl<'a> Call<'a> {
    fn of(kind: Kind, args: &'a [Expr]) -> Result<Self, EvalError> {
        let [
            item,
            path,
            returning,
            wrapper,
            quotes,
            ek,
            ed,
            rk,
            rd,
            passing @ ..,
        ] = args
        else {
            return Err(raised("XX000", "malformed SQL/JSON query call"));
        };
        let target = match (returning, kind) {
            (Expr::Cast { target, .. }, _) => target.clone(),
            (_, Kind::Query) => CastTarget::Jsonb,
            (_, Kind::Value) => CastTarget::Text,
            (_, Kind::Exists) => CastTarget::Bool,
        };
        Ok(Self {
            kind,
            item,
            path,
            target,
            wrapper: keyword(wrapper),
            omit_quotes: keyword(quotes) == "omit",
            on_empty: (keyword(ek), ed),
            on_error: (keyword(rk), rd),
            passing,
            column: None,
        })
    }

    fn run(&self, row: &Row<'static>, ctx: &EvalContext<'_>) -> Result<Value<'static>, EvalError> {
        // a constant DEFAULT is read as the type before anything runs
        for (kw, d) in [self.on_empty, self.on_error] {
            if kw == "default" && matches!(d, Expr::Literal(_)) {
                self.cast(d.clone(), row, ctx)?;
            }
        }
        let doc = eval_expr(self.item, row, ctx)?;
        let path = eval_expr(self.path, row, ctx)?;
        if matches!(doc, Value::Null) || matches!(path, Value::Null) {
            return Ok(Value::Null);
        }
        let doc = match doc {
            Value::Json(s) => s.into_owned(),
            other => {
                let text = crate::eval::value_to_text(&other);
                let checked = self.cast_text(&text, CastTarget::Json, row, ctx)?;
                crate::eval::value_to_text(&checked)
            }
        };
        let doc = crate::json::parse(&doc).map_err(|e| EvalError::TypeMismatch {
            detail: alloc::format!("invalid input syntax for type json: {e}"),
        })?;
        let vars = self.vars(row, ctx)?;
        let path = crate::eval::value_to_text(&path);
        let items = crate::json::jsonpath::sqljson_items(&doc, &path, vars.as_ref())?;
        self.finish(items, row, ctx)
    }
}
