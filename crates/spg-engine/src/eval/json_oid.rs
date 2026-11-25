//! An `oid` in JSON is a string, as PostgreSQL 18.6 writes every type it
//! does not count as a number; SPG holds one as an integer, so the
//! argument's static type (or, inside a whole row, its column's) decides.

use alloc::string::ToString;

use spg_sql::ast::Expr;
use spg_storage::{DataType, Value};

use super::EvalContext;

fn as_text(v: &mut Value<'static>) {
    let n = match v {
        Value::BigInt(n) => *n,
        Value::Int(n) => i64::from(*n),
        _ => return,
    };
    *v = Value::text(n.to_string());
}

/// Whether `name` builds JSON from its arguments; each of their `values` an `oid` made a string.
pub(super) fn quoted(
    name: &str,
    args: &[Expr],
    values: &mut [Value<'static>],
    ctx: &EvalContext<'_>,
) -> bool {
    if !is_json_builder(name) {
        return false;
    }
    for (arg, v) in args.iter().zip(values.iter_mut()) {
        if let Value::Composite(fields) = v {
            for (name, fv) in fields.iter_mut() {
                let mut typed = ctx.columns.iter().filter(|c| &c.name == name);
                if let (Some(c), None) = (typed.next(), typed.next())
                    && c.ty == DataType::Oid
                {
                    as_text(fv);
                }
            }
            continue;
        }
        if crate::describe::describe_expr(arg, ctx.columns).is_some_and(|s| s.ty == DataType::Oid) {
            as_text(v);
        }
    }
    true
}

/// The builders that spell a value AS JSON, and therefore owe a
/// `timestamptz` its offset and an `oid` its quotes. Aggregates (`json_agg` and friends) build
/// their arrays elsewhere and are not reached from here.
fn is_json_builder(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "to_json"
            | "to_jsonb"
            | "row_to_json"
            | "row_to_jsonb"
            | "json_build_object"
            | "jsonb_build_object"
            | "json_build_array"
            | "jsonb_build_array"
    )
}
