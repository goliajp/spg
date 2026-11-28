//! How a SQL/JSON query call reads its path's items: the function's rules
//! for them, the RETURNING type's input function, and the behavior an
//! empty result or an error falls to.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal};
use spg_storage::{Row, Value};

use super::targets::{char_limit, is_array, is_json};
use super::{Call, Kind, keyword, raised};
use crate::eval::{EvalContext, EvalError, eval_expr};
use crate::json::JsonValue;

impl Call<'_> {
    /// The value over the path's `items`, or the behavior they fall to.
    pub(super) fn finish(
        &self,
        items: Result<Vec<JsonValue>, EvalError>,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Value<'static>, EvalError> {
        match items.and_then(|items| self.read(items, row, ctx)) {
            Ok(Some(v)) => Ok(v),
            Ok(None) => self.behave(self.on_empty, None, row, ctx),
            Err(e) => self.behave(self.on_error, Some(e), row, ctx),
        }
    }

    /// `JSON path expression {in JSON_x | for column "c"} {rest}`.
    fn said(&self, function: &str, rest: &str) -> String {
        match self.column {
            Some(c) => alloc::format!("JSON path expression for column \"{c}\" {rest}"),
            None => alloc::format!("JSON path expression {function} {rest}"),
        }
    }

    /// An EXISTS answer as the RETURNING type.
    fn exists(
        &self,
        b: bool,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Value<'static>, EvalError> {
        if matches!(self.target, CastTarget::Bool) {
            return Ok(Value::Bool(b));
        }
        self.cast(Expr::Literal(Literal::Bool(b)), row, ctx)
    }

    /// The PASSING variables as one object, the jsonpath's `$name`s.
    pub(super) fn vars(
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
            return self.exists(!items.is_empty(), row, ctx).map(Some);
        }
        if items.is_empty() {
            return Ok(None);
        }
        if self.kind == Kind::Value {
            let message = &self.said("in JSON_VALUE", "must return single scalar item");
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
                let message = self.said(
                    "in JSON_QUERY",
                    "must return single item when no wrapper is requested\nHINT:  Use the WITH WRAPPER clause to wrap SQL/JSON items into an array.",
                );
                return Err(raised("22034", &message));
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
            ("error", None) => {
                let path = "no SQL/JSON item found for specified path";
                Err(match self.column {
                    Some(c) => raised("22035", &alloc::format!("{path} of column \"{c}\"")),
                    None => raised("22035", path),
                })
            }
            ("default", _) => self.cast(default.clone(), row, ctx),
            ("empty array", _) => self.cast_text("[]", self.target.clone(), row, ctx),
            ("empty object", _) => self.cast_text("{}", self.target.clone(), row, ctx),
            ("true", _) => self.exists(true, row, ctx),
            ("unknown", _) => Ok(Value::Null),
            ("", Some(_)) | ("false", _) if self.kind == Kind::Exists => {
                self.exists(false, row, ctx)
            }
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

    pub(super) fn cast(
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

    pub(super) fn cast_text(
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
