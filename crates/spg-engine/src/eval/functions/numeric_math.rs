//! `ln`, `log`, `exp` and `^` over NUMERIC, with the result scale
//! PostgreSQL gives each: at least 16 significant digits, never fewer
//! fractional digits than an argument carries, and at most 1000. The
//! digit count comes from a double-precision estimate of the result's
//! decimal weight, the same estimate PostgreSQL makes, so the two agree
//! on where the digits stop.

use spg_sql::ast::BinOp;
use spg_storage::{Value, bignum::BigNumeric};

use super::{EvalError, NO_FUNCTION_HINT, arg_type_list, value_to_f64};
use crate::eval::binop::{bignum_to_value, numeric_special_result, value_to_bignum};

const MIN_SIG_DIGITS: i64 = 16;
const MAX_SCALE: i64 = 1000;
/// Digits computed past the result scale before the one rounding.
const GUARD: i64 = 10;
const LOG10_E: f64 = 0.434294481903252;
const LN_10: f64 = 2.302585092994046;

pub(in crate::eval) fn div_accepts(ty: spg_storage::DataType) -> bool {
    use spg_storage::DataType;
    matches!(
        ty,
        DataType::SmallInt | DataType::Int | DataType::BigInt | DataType::Numeric { .. }
    )
}

pub(super) fn truncated_quotient(
    args: &[Value<'_>],
    mysql: bool,
) -> Result<Value<'static>, EvalError> {
    let [left, right] = args else {
        return Err(EvalError::WrongArity {
            name: "div".into(),
            types: arg_type_list(args),
        });
    };
    if !mysql
        && args
            .iter()
            .filter_map(Value::data_type)
            .any(|ty| !div_accepts(ty))
    {
        return Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "function div({}) does not exist{NO_FUNCTION_HINT}",
                arg_type_list(args)
            ),
        });
    }
    if matches!(left, Value::Null) || matches!(right, Value::Null) {
        return Ok(Value::Null);
    }
    let integer = |value: &Value<'_>| match value {
        Value::SmallInt(n) => Some(i128::from(*n)),
        Value::Int(n) => Some(i128::from(*n)),
        Value::BigInt(n) => Some(i128::from(*n)),
        _ => None,
    };
    if let (Some(left), Some(right)) = (integer(left), integer(right)) {
        return left
            .checked_div(right)
            .map(|quotient| Value::numeric(quotient, 0))
            .ok_or(EvalError::DivisionByZero);
    }
    if let Some(result) = numeric_special_result(BinOp::Div, left, right) {
        return result;
    }
    if let (Some(left), Some(right)) = (value_to_bignum(left), value_to_bignum(right)) {
        if right.is_zero() {
            return Err(EvalError::DivisionByZero);
        }
        let scale = i64::from(left.scale().max(right.scale()));
        let (quotient, _) = left.shift10(scale).div_rem_int(&right.shift10(scale));
        return Ok(bignum_to_value(quotient));
    }
    let non_numeric = || EvalError::TypeMismatch {
        detail: "div() needs numeric args".into(),
    };
    let left = value_to_f64(left).ok_or_else(non_numeric)?;
    let right = value_to_f64(right).ok_or_else(non_numeric)?;
    if right == 0.0 {
        return Err(EvalError::DivisionByZero);
    }
    Ok(Value::numeric((left / right) as i128, 0))
}

fn overflow() -> EvalError {
    EvalError::TypeMismatch {
        detail: "value overflows numeric format".into(),
    }
}

fn zero(scale: i64) -> BigNumeric {
    BigNumeric::from_i128(0, scale as u16)
}

/// `MIN_SIG_DIGITS` digits past a result of decimal weight `weight`, and
/// never fewer than an argument's own fractional digits.
fn result_scale(weight: i64, scales: &[u16]) -> i64 {
    let s = scales
        .iter()
        .fold(MIN_SIG_DIGITS - weight, |a, &d| a.max(i64::from(d)));
    s.clamp(0, MAX_SCALE)
}

fn approx(x: &BigNumeric) -> f64 {
    x.to_decimal_str().parse().expect("a decimal string")
}

/// `log10 |x|` for a nonzero `x`, from its leading 17 digits.
fn log10_abs(x: &BigNumeric) -> f64 {
    let w = x.decimal_weight().expect("nonzero");
    let lead = x.shift10(-w).to_decimal_str();
    let lead = lead.trim_start_matches('-');
    let m: f64 = lead[..lead.len().min(18)]
        .parse()
        .expect("a decimal string");
    libm::log10(m) + w as f64
}

/// The decimal weight of `ln x`, estimated as PostgreSQL estimates it:
/// from `x − 1` between 0.9 and 1.1, otherwise from x's leading two
/// base-10000 digit groups.
fn ln_weight(x: &BigNumeric) -> i64 {
    use core::cmp::Ordering::{Greater, Less};
    let one = BigNumeric::from_i128(1, 0);
    if x.cmp(&BigNumeric::from_i128(9, 1)) != Less
        && x.cmp(&BigNumeric::from_i128(11, 1)) != Greater
    {
        return x.sub(&one).decimal_weight().unwrap_or(0);
    }
    let Some(w) = x.decimal_weight() else {
        return 0;
    };
    let cut = 4 * (w.div_euclid(4) - 1);
    let lead = x.shift10(-cut).to_decimal_str();
    let digits: f64 = lead
        .split('.')
        .next()
        .unwrap_or("0")
        .parse()
        .expect("digits");
    let ln = crate::eval::math::f64_ln(digits) + cut as f64 * LN_10;
    libm::log10(ln.abs()) as i64
}

/// `ln x` for a positive `x`.
pub(super) fn ln(x: &BigNumeric) -> BigNumeric {
    let scale = result_scale(ln_weight(x), &[x.scale()]);
    x.ln_at(scale as u16).expect("a positive argument")
}

/// `log(base, x)` for positive operands; a base of 1 divides by zero.
pub(super) fn log(base: &BigNumeric, x: &BigNumeric) -> Result<BigNumeric, EvalError> {
    let (lb, lx) = (ln_weight(base), ln_weight(x));
    let scale = result_scale(lx - lb, &[base.scale(), x.scale()]);
    // ln base sits under the division, so its own weight buys digits twice
    let work = (scale + GUARD + 2 * lb.abs() + lx.abs() + 2) as u16;
    let ln_b = base.ln_at(work).expect("a positive base");
    let ln_x = x.ln_at(work).expect("a positive argument");
    let q = ln_x
        .div(&ln_b, (scale + GUARD) as u16)
        .ok_or(EvalError::DivisionByZero)?;
    Ok(q.round_to(scale as u16))
}

/// `e^x` at `scale`; past ±6000 it overflows, or underflows to zero.
fn exp_to(x: &BigNumeric, scale: i64) -> Result<BigNumeric, EvalError> {
    let v = approx(x);
    if v.abs() >= 6000.0 {
        return if v > 0.0 {
            Err(overflow())
        } else {
            Ok(zero(scale))
        };
    }
    Ok(x.exp_at(scale as u16))
}

pub(super) fn exp(x: &BigNumeric) -> Result<BigNumeric, EvalError> {
    let weight = (approx(x) * LOG10_E).clamp(-2000.0, 2000.0);
    exp_to(x, result_scale(weight as i64, &[x.scale()]))
}

/// `base ^ e` over NUMERIC.
pub(super) fn power(base: &BigNumeric, e: &BigNumeric) -> Result<BigNumeric, EvalError> {
    let refused = |detail: &str| EvalError::TypeMismatch {
        detail: detail.into(),
    };
    let e_neg = e.parts().0;
    if base.is_zero() && e_neg {
        return Err(refused("zero raised to a negative power is undefined"));
    }
    let whole = e.round_to(0);
    let integral = whole.cmp(e) == core::cmp::Ordering::Equal;
    if let Some(n) = whole
        .to_i128()
        .and_then(|n| i32::try_from(n).ok())
        .filter(|_| integral)
    {
        return power_int(base, i64::from(n), e.scale());
    }
    if base.parts().0 {
        return Err(refused(
            "a negative number raised to a non-integer power yields a complex result",
        ));
    }
    if base.is_zero() {
        return Ok(zero(MIN_SIG_DIGITS));
    }
    // e · ln base decides the result's weight, then e^(e · ln base)
    let val = approx(e) * log10_abs(base) * LN_10;
    if val.abs() > 6020.0 {
        return if val > 0.0 {
            Err(overflow())
        } else {
            Ok(zero(MAX_SCALE))
        };
    }
    let weight = val * LOG10_E;
    let scale = result_scale(weight as i64, &[base.scale(), e.scale()]);
    let z_scale = (scale + weight.ceil() as i64 + 1).max(0) + GUARD;
    let e_digits = e.decimal_weight().unwrap_or(0).max(0) + 1;
    let ln_b = base
        .ln_at((z_scale + e_digits + 1) as u16)
        .expect("a positive base");
    exp_to(&e.mul(&ln_b).round_to(z_scale as u16), scale)
}

fn power_int(base: &BigNumeric, n: i64, e_scale: u16) -> Result<BigNumeric, EvalError> {
    let f = if base.is_zero() {
        0.0
    } else {
        n as f64 * log10_abs(base)
    };
    if f > 131_072.0 {
        return Err(overflow());
    }
    if f + 1.0 < -(MAX_SCALE as f64) {
        return Ok(zero(MAX_SCALE));
    }
    let scale = result_scale(f as i64, &[base.scale(), e_scale]);
    Ok(base
        .pow_int_at(n, scale as u16, f.floor() as i64 + 1)
        .expect("a zero base was refused a negative power"))
}
