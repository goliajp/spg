//! Arithmetic against an unknown-type string literal coerces the literal to
//! the numeric operand's type (`5 + '3'`, `'10' - 2`, `1.5 + '2'`), mirroring
//! PG's implicit unknown → typed cast. Only the arithmetic operators: `||`
//! keeps its number→text rule and comparisons coerce inside compare(). A
//! literal that won't parse falls through to the normal type-mismatch error.

use spg_sql::ast::BinOp;
use spg_storage::{DataType, Value};

/// The pair with the literal read as the other side's number, or `None`.
pub(super) fn literal_as_number(
    op: BinOp,
    l: &Value<'static>,
    r: &Value<'static>,
) -> Option<(Value<'static>, Value<'static>)> {
    if !matches!(
        op,
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod
    ) {
        return None;
    }
    let number = |v: &Value<'_>| {
        v.data_type().filter(|t| {
            matches!(
                t,
                DataType::Int
                    | DataType::BigInt
                    | DataType::SmallInt
                    | DataType::Float
                    | DataType::Numeric { .. }
            )
        })
    };
    let read = |s: &str, dt| crate::conversions::coerce_value(Value::text(s), dt, "", 0).ok();
    match (l, r) {
        (Value::Text(s), r) => Some((read(s, number(r)?)?, r.clone())),
        (l, Value::Text(s)) => Some((l.clone(), read(s, number(l)?)?)),
        _ => None,
    }
}
