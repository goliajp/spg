//! A JSON aggregate's `oid` inputs are written as strings, as PostgreSQL
//! 18.6 writes every type it does not count as a number; SPG holds an oid as
//! an integer, so the argument's static type decides. `json_agg` quotes its
//! elements, `json_object_agg` its values (its keys are strings already).
//! A record's timestamptz fields are written in the session's zone.

use alloc::string::ToString;

use spg_storage::{DataType, Value};

use super::{AggSpec, AggState, finalize};
use crate::eval::{EvalContext, EvalError, record_tz};

fn is_oid(e: Option<&spg_sql::ast::Expr>, ctx: &EvalContext<'_>) -> bool {
    e.and_then(|e| crate::describe::describe_expr(e, ctx.columns))
        .is_some_and(|s| s.ty == DataType::Oid)
}

fn as_text(items: &mut [Value<'static>]) {
    for v in items {
        if let Value::BigInt(n) = v {
            *v = Value::text(n.to_string());
        }
    }
}

/// [`finalize`] for `spec`, its `oid` inputs as strings when it builds JSON.
pub(super) fn finalized(
    spec: &AggSpec,
    st: &AggState,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let elements = spec.name.starts_with("json_agg")
        || spec.name.starts_with("jsonb_agg")
        || spec.name == "json_arrayagg";
    let values = spec.name.contains("object_agg") || spec.name == "json_objectagg";
    let quoted = if elements && is_oid(spec.arg.as_ref(), ctx) {
        let mut st = st.clone();
        as_text(&mut st.items);
        Some(st)
    } else if values && is_oid(spec.arg2.as_ref(), ctx) {
        let mut st = st.clone();
        as_text(&mut st.aux_items);
        Some(st)
    } else if elements && st.items.iter().any(record_tz::holds_zoned) {
        let mut st = st.clone();
        (st.items.iter_mut()).for_each(|v| record_tz::json_record(v, ctx));
        Some(st)
    } else if values && st.aux_items.iter().any(record_tz::holds_zoned) {
        let mut st = st.clone();
        (st.aux_items.iter_mut()).for_each(|v| record_tz::json_record(v, ctx));
        Some(st)
    } else {
        None
    };
    finalize(&spec.name, quoted.as_ref().unwrap_or(st), ctx.mysql_dialect)
}
