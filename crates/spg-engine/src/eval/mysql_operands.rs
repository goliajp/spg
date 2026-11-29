//! MySQL's reading of the operands of an arithmetic or comparison operator.

use spg_sql::ast::BinOp;
use spg_storage::Value;

use super::{
    is_numeric_type, mysql_arith, mysql_bytes_as_number, mysql_number_of, text_as_temporal,
};

/// v7.39 (round 350/351, M7 + M11) — how MySQL reads a TEXT operand of an
/// arithmetic or comparison operator (`'1abc'+0` is 1; two strings compare
/// as strings, a mixed pair numerically); the identity in the PG dialect.
#[inline(never)]
pub(super) fn mysql_operand_reading_pair(
    op: BinOp,
    l: Value<'static>,
    r: Value<'static>,
) -> (Value<'static>, Value<'static>) {
    if !mysql_coerces(op) {
        return (l, r);
    }
    match (&l, &r) {
        (Value::Text(t), Value::Interval { .. }) => (text_as_temporal(t).unwrap_or(l.clone()), r),
        (Value::Interval { .. }, Value::Text(t)) => {
            let rr = text_as_temporal(t).unwrap_or(r.clone());
            (l, rr)
        }
        // v7.39 (round 353, M10) — a boolean IS an integer in MySQL, so
        // `!1 + 1` is 1 (measured). It was `operator does not exist:
        // boolean + integer`.
        (Value::Bool(b), other)
            if mysql_arith(op) && other.data_type().is_some_and(is_numeric_type) =>
        {
            (Value::BigInt(i64::from(*b)), r)
        }
        (other, Value::Bool(b))
            if mysql_arith(op) && other.data_type().is_some_and(is_numeric_type) =>
        {
            let rr = Value::BigInt(i64::from(*b));
            (l, rr)
        }
        (Value::Text(t), other) if other.data_type().is_some_and(is_numeric_type) => {
            (mysql_number_of(t), r)
        }
        (other, Value::Text(t)) if other.data_type().is_some_and(is_numeric_type) => {
            let rr = mysql_number_of(t);
            (l, rr)
        }
        // v7.39 (round 367, M20 P2) — a binary string beside a number
        // reads as its big-endian integer value (`0x10 + 0` = 16,
        // `0x10 = 16` is true). Beside a Text operand it stays bytes so
        // the byte-wise string compare (`0x61 = 'a'`) still fires.
        (Value::Bytes(b), other) if other.data_type().is_some_and(is_numeric_type) => {
            (mysql_bytes_as_number(b), r)
        }
        (other, Value::Bytes(b)) if other.data_type().is_some_and(is_numeric_type) => {
            let rr = mysql_bytes_as_number(b);
            (l, rr)
        }
        // Arithmetic between two strings is numeric; comparison is not.
        (Value::Text(a), Value::Text(b)) if mysql_arith(op) => {
            (mysql_number_of(a), mysql_number_of(b))
        }
        _ => (l, r),
    }
}

/// A string beside a number, which MySQL compares as numbers and the
/// by-reference comparison would compare as PostgreSQL does.
pub(crate) fn text_beside_number(a: &Value<'_>, b: &Value<'_>) -> bool {
    let num = |v: &Value<'_>| v.data_type().is_some_and(is_numeric_type);
    let text = |v: &Value<'_>| matches!(v, Value::Text(_) | Value::BpChar(_));
    (text(a) && num(b)) || (num(a) && text(b))
}

/// Which operators take MySQL's string→number reading.
const fn mysql_coerces(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Add
            | BinOp::Sub
            | BinOp::Mul
            | BinOp::Div
            | BinOp::Mod
            | BinOp::Eq
            | BinOp::NotEq
            | BinOp::Lt
            | BinOp::LtEq
            | BinOp::Gt
            | BinOp::GtEq
    )
}

/// MySQL computes `+ - *` over integers in BIGINT, so `2147483647 + 1` is
/// 2147483648 where PostgreSQL's int4 overflows (measured on MySQL 9).
pub(super) fn mysql_wide_integers(
    op: BinOp,
    l: Value<'static>,
    r: Value<'static>,
) -> (Value<'static>, Value<'static>) {
    let wide = |v: &Value<'_>| match v {
        Value::SmallInt(n) => Some(i64::from(*n)),
        Value::Int(n) => Some(i64::from(*n)),
        _ => None,
    };
    if !matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Mod) {
        return (l, r);
    }
    match (wide(&l), wide(&r)) {
        (Some(a), Some(b)) => (Value::BigInt(a), Value::BigInt(b)),
        (Some(a), None) if matches!(r, Value::BigInt(_)) => (Value::BigInt(a), r),
        (None, Some(b)) if matches!(l, Value::BigInt(_)) => (l, Value::BigInt(b)),
        _ => (l, r),
    }
}
