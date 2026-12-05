//! MySQL's reading of the operands of an arithmetic or comparison operator.

use alloc::string::String;

use spg_sql::ast::BinOp;
use spg_storage::{DataType, Value};

use super::{
    is_numeric_type, mysql_arith, mysql_number_of, parse_date_literal, parse_timestamp_literal,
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
    // and compares one with a number as a number (`DATE '2020-01-02' = 20200102`)
    let interval = |v: &Value<'_>| matches!(v, Value::Interval { .. });
    let num = |v: &Value<'_>| v.data_type().is_some_and(is_numeric_type);
    let (l, r) = if mysql_arith(op) && !interval(&l) && !interval(&r) || num(&l) || num(&r) {
        (temporal_number(l), temporal_number(r))
    } else {
        (l, r)
    };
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

/// MySQL computes with a date, datetime or time as the number its digits
/// spell: `DATE '2020-01-02' + 0` is 20200102, `TIME '-1:00:00.25' + 0` is
/// -10000.25, `TIME '10:00:00' - TIME '01:00:00'` is 90000.
pub(crate) fn temporal_number(v: Value<'static>) -> Value<'static> {
    let shown = match &v {
        Value::Date(d) => super::format_date(*d),
        Value::Timestamp(us) => super::format_timestamp(*us),
        Value::Time(us) => super::format_time(*us),
        _ => return v,
    };
    let (neg, body) = shown
        .strip_prefix('-')
        .map_or((false, &*shown), |b| (true, b));
    let (whole, frac) = body.split_once('.').unwrap_or((body, ""));
    let digits: alloc::string::String = whole
        .chars()
        .filter(|c| *c != '-' && *c != ' ' && *c != ':')
        .collect();
    let (Ok(w), Ok(f)) = (
        digits.parse::<i128>(),
        alloc::format!("0{frac}").parse::<i128>(),
    ) else {
        return v;
    };
    let scale = u32::try_from(frac.len()).unwrap_or(0);
    let scaled = w * 10i128.pow(scale) + f;
    let scaled = if neg { -scaled } else { scaled };
    if scale == 0 {
        i64::try_from(scaled).map_or_else(|_| Value::numeric(scaled, 0), Value::BigInt)
    } else {
        Value::numeric(scaled, u16::try_from(scale).unwrap_or(0))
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

pub(super) fn like_bytes(v: &Value<'_>, pattern: &Value<'_>) -> bool {
    matches!(v, Value::Bytes(_)) || matches!(pattern, Value::Bytes(_))
}

/// MySQL compares a number or a date with LIKE by its text, as it would
/// print it: `id LIKE '1%'` matches 1 and 10. PostgreSQL has no LIKE for
/// them and refuses it.
///
/// `v` as LIKE reads it in a MySQL session: its text unless it is text or NULL.
///
/// Beside a binary string LIKE compares `bytes`, a character for each.
pub(super) fn like_operand<'a>(
    v: Value<'a>,
    bytes: bool,
    ctx: &super::EvalContext<'_>,
) -> Value<'a> {
    let chars = |b: &[u8]| Value::text(b.iter().map(|b| char::from(*b)).collect::<String>());
    match v {
        Value::Bytes(b) if bytes => chars(&b),
        Value::Null => v,
        v if bytes => chars(super::value_to_text(&v).as_bytes()),
        Value::Text(_) | Value::BpChar(_) => v,
        v if ctx.mysql_dialect => Value::text(super::value_to_text(&v)),
        v => v,
    }
}

/// MySQL's `x + INTERVAL n unit` (and `x - INTERVAL …`) reads `x` as a date
/// or a datetime: a number, or a string of digits, by its YYYYMMDD,
/// YYMMDD, YYYYMMDDHHMMSS or YYMMDDHHMMSS digits, a fraction dropped with
/// a warning. One that is no date makes the sum NULL, with warning 1292.
/// SPG refused an integer column (`operator Add not defined for integer and
/// INTERVAL`) and read a string of digits as an interval.
///
/// Read the operand an interval is added to, in place. `true` when it is
/// no date and the sum is NULL.
fn interval_operand(op: BinOp, l: &mut Value<'static>, r: &mut Value<'static>) -> bool {
    let operand = match (op, &*l, &*r) {
        (BinOp::Add | BinOp::Sub, _, Value::Interval { .. }) => l,
        (BinOp::Add, Value::Interval { .. }, _) => r,
        _ => return false,
    };
    let (digits, shown) = match &*operand {
        Value::SmallInt(n) => (Some(i64::from(*n)), alloc::format!("{n}")),
        Value::Int(n) => (Some(i64::from(*n)), alloc::format!("{n}")),
        Value::BigInt(n) => (Some(*n), alloc::format!("{n}")),
        Value::Text(s) => {
            let v = super::mysql_dates::value(s);
            let none = v.is_none();
            if none {
                crate::mysql_truncation::note_datetime(s);
            }
            *operand = v.unwrap_or(Value::Null);
            return none;
        }
        Value::Numeric { .. } | Value::Real(_) | Value::Float(_) => {
            let shown = super::value_to_text(operand);
            let whole = shown.split('.').next().and_then(|w| w.parse().ok());
            (whole, shown)
        }
        _ => return false,
    };
    match digits.and_then(super::functions::mysql_int_as_temporal) {
        Some(v) => {
            // a date read off a number with a fraction drops it, and says so
            if shown.contains('.') {
                crate::mysql_truncation::note_message(alloc::format!(
                    "Truncated incorrect date value: '{shown}'"
                ));
            }
            *operand = v;
            false
        }
        None => {
            crate::mysql_truncation::note_datetime(&shown);
            true
        }
    }
}

/// A MySQL binary operator: an interval's operand read as a date first.
/// Out of `eval_expr`'s frame, which its depth guard budgets.
#[inline(never)]
pub(super) fn interval_apply(
    op: BinOp,
    lhs: &spg_sql::ast::Expr,
    rhs: &spg_sql::ast::Expr,
    mut l: Value<'static>,
    mut r: Value<'static>,
    ctx: &super::EvalContext<'_>,
) -> Result<Value<'static>, super::EvalError> {
    if interval_operand(op, &mut l, &mut r) {
        return Ok(Value::Null);
    }
    match op {
        BinOp::Add | BinOp::Sub if matches!(r, Value::Interval { .. }) => {
            promote_for_compound_interval(&mut l, rhs);
        }
        BinOp::Add if matches!(l, Value::Interval { .. }) => {
            promote_for_compound_interval(&mut r, lhs);
        }
        _ => {}
    }
    super::apply_binary_mysql_unsigned(op, lhs, rhs, l, r, ctx)
}

pub(super) fn promote_for_compound_interval(v: &mut Value<'static>, expr: &spg_sql::ast::Expr) {
    if let Value::Date(days) = v
        && spg_sql::mysql_interval::CompoundUnit::in_expr(expr)
            .is_some_and(spg_sql::mysql_interval::CompoundUnit::has_clock)
    {
        *v = Value::Timestamp(crate::conversions::date_days_to_micros(*days));
    }
}

/// A MySQL binary string (a `0x…` / `X'…'` / `b'…'` literal, backed by `Value::Bytes`) reads as its
/// bytes' BIG-ENDIAN unsigned integer in a numeric context: `0x4142 + 0` is 16706, `0x10 = 16` is
/// true (measured on MariaDB 11). Only the low 16 bytes participate — a hex literal used in
/// arithmetic is at most an 8-byte BIGINT in practice — and a value past `i64::MAX` becomes a
/// NUMERIC so nothing wraps negative.
pub(crate) fn mysql_bytes_as_number(b: &[u8]) -> Value<'static> {
    let start = b.len().saturating_sub(16);
    let acc = b[start..]
        .iter()
        .fold(0u128, |a, &x| (a << 8) | u128::from(x));
    if acc <= i64::MAX as u128 {
        #[allow(clippy::cast_possible_truncation)]
        Value::BigInt(acc as i64)
    } else {
        crate::conversions::big_literal_to_value(&alloc::format!("{acc}"))
    }
}

/// A date / timestamp string as its temporal value, or `None` when it is
/// not one (in which case the operand is left exactly as it was).
pub(super) fn text_as_temporal(t: &str) -> Option<Value<'static>> {
    parse_timestamp_literal(t)
        .map(Value::Timestamp)
        .or_else(|| parse_date_literal(t).map(Value::Date))
}

/// Whether both are strings, character or binary.
pub(super) fn mysql_strings(a: DataType, b: DataType) -> bool {
    let string = |t| {
        matches!(
            t,
            DataType::Text | DataType::Varchar(_) | DataType::Char(_) | DataType::Bytes
        )
    };
    string(a) && string(b)
}
