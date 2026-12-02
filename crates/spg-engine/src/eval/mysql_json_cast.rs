//! `CAST(x AS JSON)` of what is no string, in a MySQL session: a number is
//! that JSON number, a truth value `true` or `false`, a date its text, as
//! `JSON_ARRAY(x)` holds each of them. Measured on MySQL 9.7.

use alloc::string::String;

use spg_sql::ast::CastTarget;
use spg_storage::Value;

use super::{EvalContext, EvalError};

pub(super) fn cast(
    v: &Value<'static>,
    target: &CastTarget,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    let written = matches!(
        v,
        Value::Null | Value::Text(_) | Value::Json(_) | Value::BpChar(_)
    );
    if !ctx.mysql_dialect || written || !matches!(target, CastTarget::Json | CastTarget::Jsonb) {
        return Ok(None);
    }
    let held = super::apply_function("json_array", core::slice::from_ref(v), ctx)?;
    Ok(match held {
        Value::Json(s) | Value::Text(s) => s
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .map(|s| Value::json(String::from(s))),
        _ => None,
    })
}
