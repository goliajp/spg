use alloc::boxed::Box;

use spg_sql::ast::{BinOp, Expr, Literal};
use spg_storage::{Row, Value, bignum::BigNumeric};

use super::NumAcc;
use crate::eval::binop::{bignum_to_value, value_to_bignum};

pub(super) fn exact(acc: &NumAcc) -> Value<'static> {
    let integer = BigNumeric::from_i128(i128::from(acc.sum_int), 0);
    let decimal = acc
        .sum_big
        .as_deref()
        .cloned()
        .unwrap_or_else(|| BigNumeric::from_i128(acc.sum_num_scaled, acc.sum_num_scale));
    let sum = decimal.add(&integer);
    let display = sum.scale().saturating_add(4).min(30);
    // MySQL's AVG divides in nine-digit groups, truncating the last group.
    let internal = sum.scale().saturating_add(4).div_ceil(9) * 9;
    let scaled = sum.shift10(i64::from(internal));
    let count = BigNumeric::from_i128(i128::from(acc.count), 0);
    let (quotient, _) = scaled.div_rem_int(&count);
    let value = quotient.shift10(-i64::from(internal));
    Value::NumericBig(Box::new(value.with_mysql_avg_scale(display)))
}

pub(crate) fn materialize(value: Value<'static>) -> Value<'static> {
    if let Value::NumericBig(decimal) = &value
        && let Some(scale) = decimal.mysql_avg_scale()
    {
        return bignum_to_value(decimal.round_to(scale));
    }
    value
}

pub(crate) fn exact_value(value: Value<'static>) -> Value<'static> {
    match value {
        Value::NumericBig(decimal) if decimal.mysql_avg_scale().is_some() => {
            bignum_to_value(decimal.round_to(decimal.scale()))
        }
        value => value,
    }
}

pub(crate) fn materialize_rows(rows: &mut [Row<'static>], mysql: bool) {
    if mysql {
        for value in rows.iter_mut().flat_map(|row| &mut row.values) {
            *value = materialize(core::mem::replace(value, Value::Null));
        }
    }
}

pub(crate) fn arithmetic(op: BinOp, left: &Value<'_>, right: &Value<'_>) -> Option<Value<'static>> {
    let extra_left = average_scale(left);
    let extra_right = average_scale(right);
    if extra_left.is_none() && extra_right.is_none() {
        return None;
    }
    let (left, right) = (value_to_bignum(left)?, value_to_bignum(right)?);
    let (ls, rs) = (
        extra_left.unwrap_or_else(|| left.scale()),
        extra_right.unwrap_or_else(|| right.scale()),
    );
    let result = match op {
        BinOp::Add => left.add(&right).round_to(ls.max(rs)),
        BinOp::Sub => left.sub(&right).round_to(ls.max(rs)),
        BinOp::Mul => left.mul(&right).round_to(ls.saturating_add(rs).min(30)),
        BinOp::Div => left.div(&right, ls.saturating_add(4).min(30))?,
        BinOp::Mod => {
            let internal = i64::from(left.scale().max(right.scale()));
            let (_, remainder) = left.shift10(internal).div_rem_int(&right.shift10(internal));
            remainder.shift10(-internal).round_to(ls.max(rs))
        }
        _ => return None,
    };
    Some(bignum_to_value(result))
}

pub(crate) fn rounding(name: &str, args: &[Value<'_>]) -> Option<Value<'static>> {
    if !matches!(name, "round" | "truncate" | "trunc") {
        return None;
    }
    let [Value::NumericBig(decimal), rest @ ..] = args else {
        return None;
    };
    let display = i64::from(decimal.mysql_avg_scale()?);
    let scale = match rest {
        [] => 0,
        [Value::SmallInt(scale)] => i64::from(*scale),
        [Value::Int(scale)] => i64::from(*scale),
        [Value::BigInt(scale)] => *scale,
        _ => return None,
    }
    .min(display)
    .max(-65);
    let shifted = decimal.shift10(scale);
    let result = if name == "round" {
        shifted.round_to(0)
    } else {
        let units = BigNumeric::from_i128(1, 0).shift10(i64::from(shifted.scale()));
        let (whole, _) = shifted.div_rem_int(&units);
        whole
    };
    Some(bignum_to_value(result.shift10(-scale)))
}

// Only evaluated values carry a suffix: a parsed decimal is plain decimal text.
const AVERAGE_SCALE_SEPARATOR: char = '\0';

pub(crate) fn literal(decimal: &BigNumeric) -> Expr {
    let mut exact = decimal.exact_decimal_str();
    if let Some(scale) = decimal.mysql_avg_scale() {
        use core::fmt::Write;
        let _ = write!(exact, "{AVERAGE_SCALE_SEPARATOR}{scale}");
    }
    Expr::Literal(Literal::NumericBig(exact))
}

pub(crate) fn read_literal(encoded: &str) -> Option<Value<'static>> {
    let (exact, scale) = encoded.split_once(AVERAGE_SCALE_SEPARATOR)?;
    let decimal = BigNumeric::from_decimal_str(exact)?.with_mysql_avg_scale(scale.parse().ok()?);
    Some(Value::NumericBig(Box::new(decimal)))
}

pub(crate) fn average_scale(value: &Value<'_>) -> Option<u16> {
    match value {
        Value::NumericBig(decimal) => decimal.mysql_avg_scale(),
        _ => None,
    }
}
