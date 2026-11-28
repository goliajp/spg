//! `JSON_EXISTS`, `JSON_VALUE` and `JSON_QUERY`, as PostgreSQL 18.6 runs
//! them: the path over the context item, its items read by the function's
//! rules (one scalar for JSON_VALUE, one item or a wrapped array for
//! JSON_QUERY), the result read as the RETURNING type by that type's input
//! function, and an empty result or an error answered by the behavior the
//! call names. An error the path raises while it runs, or the coercion of
//! its result, falls to ON ERROR; a malformed path, an unknown variable and
//! a DEFAULT that cannot be read as the type are raised.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal};
use spg_storage::{Row, Value};

use crate::eval::{EvalContext, EvalError, eval_expr};
use crate::json::JsonValue;

mod refused;
mod targets;
pub(crate) use refused::refused;
use targets::{char_limit, is_array, is_json};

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
        let result = items.and_then(|items| self.read(items, row, ctx));
        match result {
            Ok(Some(v)) => Ok(v),
            Ok(None) => self.behave(self.on_empty, None, row, ctx),
            Err(e) => self.behave(self.on_error, Some(e), row, ctx),
        }
    }

    /// The PASSING variables as one object, the jsonpath's `$name`s.
    fn vars(
        &self,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Option<JsonValue>, EvalError> {
        if self.passing.is_empty() {
            return Ok(None);
        }
        let mut fields = Vec::new();
        for pair in self.passing.chunks(2) {
            let [name, e] = pair else { continue };
            let v = eval_expr(e, row, ctx)?;
            let j = match &v {
                Value::Null => JsonValue::Null,
                Value::Bool(b) => JsonValue::Bool(*b),
                Value::Json(s) => crate::json::parse(s).unwrap_or(JsonValue::Null),
                Value::SmallInt(_)
                | Value::Int(_)
                | Value::BigInt(_)
                | Value::Float(_)
                | Value::Real(_)
                | Value::Numeric { .. } => JsonValue::NumberText(crate::eval::value_to_text(&v)),
                other => JsonValue::String(crate::eval::value_to_text(other)),
            };
            fields.push((String::from(keyword(name)), j));
        }
        Ok(Some(JsonValue::Object(fields)))
    }

    /// The call's value over the path's `items`; `None` when there are none.
    fn read(
        &self,
        items: Vec<JsonValue>,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Option<Value<'static>>, EvalError> {
        if self.kind == Kind::Exists {
            return Ok(Some(Value::Bool(!items.is_empty())));
        }
        if items.is_empty() {
            return Ok(None);
        }
        if self.kind == Kind::Value {
            let message = "JSON path expression in JSON_VALUE must return single scalar item";
            let [one] = items.as_slice() else {
                return Err(raised("22034", message));
            };
            return match one {
                JsonValue::Null => Ok(Some(Value::Null)),
                JsonValue::Array(_) | JsonValue::Object(_) => Err(raised("2203F", message)),
                j if is_json(&self.target) => self.coerce(&j.to_json_text(), row, ctx).map(Some),
                JsonValue::String(s) => self.coerce(s, row, ctx).map(Some),
                JsonValue::Bool(b) => self.coerce(if *b { "t" } else { "f" }, row, ctx).map(Some),
                j => self.coerce(&j.to_json_text(), row, ctx).map(Some),
            };
        }
        let one = match (self.wrapper, items.len()) {
            ("unconditional", _) | ("conditional", 2..) => JsonValue::Array(items),
            (_, 1) => items.into_iter().next().expect("one item"),
            _ => {
                return Err(raised(
                    "22034",
                    "JSON path expression in JSON_QUERY must return single item when no wrapper is requested\nHINT:  Use the WITH WRAPPER clause to wrap SQL/JSON items into an array.",
                ));
            }
        };
        self.query_value(&one, row, ctx).map(Some)
    }

    /// A JSON_QUERY result read as the RETURNING type.
    fn query_value(
        &self,
        j: &JsonValue,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Value<'static>, EvalError> {
        if let (true, JsonValue::String(s)) = (self.omit_quotes, j) {
            return self.coerce(s, row, ctx);
        }
        if is_array(&self.target) {
            let filled = crate::json_populate::filled(j, "")?;
            return self.coerce(&crate::eval::value_to_text(&filled), row, ctx);
        }
        let jsonb = self.cast_text(&j.to_json_text(), CastTarget::Jsonb, row, ctx)?;
        self.coerce(&crate::eval::value_to_text(&jsonb), row, ctx)
    }

    /// The behavior `(kw, default)` names, `error` the error that led to it.
    fn behave(
        &self,
        (kw, default): (&str, &Expr),
        error: Option<EvalError>,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Value<'static>, EvalError> {
        match (kw, error) {
            ("error", Some(e)) => Err(e),
            ("error", None) => Err(raised("22035", "no SQL/JSON item found for specified path")),
            ("default", _) => self.cast(default.clone(), row, ctx),
            ("empty array", _) => self.cast_text("[]", self.target.clone(), row, ctx),
            ("empty object", _) => self.cast_text("{}", self.target.clone(), row, ctx),
            ("true", _) => Ok(Value::Bool(true)),
            ("unknown", _) => Ok(Value::Null),
            ("", Some(_)) | ("false", _) if self.kind == Kind::Exists => Ok(Value::Bool(false)),
            _ => Ok(Value::Null),
        }
    }

    /// `text` read as the RETURNING type, a character type's length a limit
    /// rather than a cut, as an input function holds it.
    fn coerce(
        &self,
        text: &str,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Value<'static>, EvalError> {
        if let Some((n, shown)) = char_limit(&self.target)
            && text.trim_end_matches(' ').chars().count() > n
        {
            let message = alloc::format!("value too long for type {shown}({n})");
            return Err(raised("22001", &message));
        }
        self.cast_text(text, self.target.clone(), row, ctx)
    }

    fn cast(
        &self,
        e: Expr,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Value<'static>, EvalError> {
        let cast = Expr::Cast {
            expr: Box::new(e),
            target: self.target.clone(),
        };
        eval_expr(&cast, row, ctx)
    }

    fn cast_text(
        &self,
        text: &str,
        target: CastTarget,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Value<'static>, EvalError> {
        let cast = Expr::Cast {
            expr: Box::new(Expr::Literal(Literal::String(String::from(text)))),
            target,
        };
        eval_expr(&cast, row, ctx)
    }
}
