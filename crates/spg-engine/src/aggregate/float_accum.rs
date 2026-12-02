//! The float8 accumulators of the variance and regression aggregates, as
//! PostgreSQL 18.6 keeps them: the Youngs-Cramer running sum of squared
//! deviations, which rounds as PostgreSQL's does where the naive
//! `N·Σx² − (Σx)²` does not. Finite inputs that drive a sum to infinity
//! are refused, `value out of range: overflow`; an infinite input makes
//! the deviation sums NaN.

use alloc::borrow::Cow;

use crate::eval::EvalError;

fn overflow() -> EvalError {
    EvalError::Raised {
        sqlstate: Cow::Borrowed("22003"),
        message: alloc::string::String::from("value out of range: overflow"),
    }
}

/// Fold `x`, the `n`th input, into `sx` (Σx) and `sxx` (the sum of squared deviations).
#[allow(clippy::cast_precision_loss)]
pub(super) fn step(n: i64, sx: f64, sxx: f64, x: f64) -> Result<(f64, f64), EvalError> {
    let new_sx = sx + x;
    if n == 1 {
        let sxx = if x.is_finite() { sxx } else { f64::NAN };
        return Ok((new_sx, sxx));
    }
    let nf = n as f64;
    let tmp = x * nf - new_sx;
    let mut new_sxx = sxx + tmp * tmp / (nf * (nf - 1.0));
    if new_sx.is_infinite() || new_sxx.is_infinite() {
        if !sx.is_infinite() && !x.is_infinite() {
            return Err(overflow());
        }
        new_sxx = f64::NAN;
    }
    Ok((new_sx, new_sxx))
}

/// As [`step`], in MySQL: `n` inputs' mean and the sum of squared deviations from it, Welford's
/// recurrence, whose last digit is MySQL 9.7's (`variance` of 1, 2, 4 is 1.5555555555555554).
#[allow(clippy::cast_precision_loss)]
pub(super) fn mysql_step(n: i64, mean: f64, dev: f64, x: f64) -> Result<(f64, f64), EvalError> {
    if n == 1 {
        return Ok((x, 0.0));
    }
    let off = x - mean;
    let new_mean = mean + off / n as f64;
    let new_dev = dev + off * (x - new_mean);
    if !new_dev.is_finite() {
        return Err(overflow());
    }
    Ok((new_mean, new_dev))
}

/// Fold the `n`th pair `(x, y)` into `[Σx, Σy, Sxx, Syy, Sxy]`.
#[allow(clippy::cast_precision_loss)]
pub(super) fn pair_step(n: i64, sums: [f64; 5], x: f64, y: f64) -> Result<[f64; 5], EvalError> {
    let [sx, sy, mut sxx, mut syy, mut sxy] = sums;
    let (new_sx, new_sy) = (sx + x, sy + y);
    if n == 1 {
        if !x.is_finite() {
            (sxx, sxy) = (f64::NAN, f64::NAN);
        }
        if !y.is_finite() {
            (syy, sxy) = (f64::NAN, f64::NAN);
        }
        return Ok([new_sx, new_sy, sxx, syy, sxy]);
    }
    let nf = n as f64;
    let (tmp_x, tmp_y) = (x * nf - new_sx, y * nf - new_sy);
    let scale = 1.0 / (nf * (nf - 1.0));
    let mut out = [
        new_sx,
        new_sy,
        sxx + tmp_x * tmp_x * scale,
        syy + tmp_y * tmp_y * scale,
        sxy + tmp_x * tmp_y * scale,
    ];
    if out.iter().any(|v| v.is_infinite()) {
        let finite_in =
            !sx.is_infinite() && !x.is_infinite() && !sy.is_infinite() && !y.is_infinite();
        if finite_in {
            return Err(overflow());
        }
        for v in &mut out[2..] {
            if v.is_infinite() {
                *v = f64::NAN;
            }
        }
    }
    Ok(out)
}

/// `sum + x` for `sum(float8)` / `sum(float4)`, whose type's largest finite value is `limit`:
/// finite operands past it are refused, an infinite one carries.
pub(super) fn add(sum: f64, x: f64, limit: f64) -> Result<f64, EvalError> {
    let out = sum + x;
    if out.abs() > limit && sum.is_finite() && x.is_finite() {
        return Err(overflow());
    }
    Ok(out)
}
