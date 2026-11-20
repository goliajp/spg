//! `pg_lsn + numeric`, `numeric + pg_lsn` and `pg_lsn - numeric`: the sum
//! is taken exactly and rounded half away from zero to a byte position, as
//! PostgreSQL 18.6 does (`'0/48'::pg_lsn + 0.5` is `0/49`); a NaN or an
//! infinity is refused.

use spg_storage::{NumericKind, Value};

use crate::eval::EvalError;

/// The shifted location, or `None` when the operands are not a pg_lsn and a
/// number this operator takes.
pub(super) fn shift(l: &Value, r: &Value, sub: bool) -> Option<Result<Value<'static>, EvalError>> {
    let (base, delta) = match (l, r) {
        (Value::PgLsn(a), other) => (*a, other),
        (other, Value::PgLsn(a)) if !sub => (*a, other),
        _ => return None,
    };
    let (scaled, scale) = match delta {
        Value::SmallInt(n) => (i128::from(*n), 0),
        Value::Int(n) => (i128::from(*n), 0),
        Value::BigInt(n) => (i128::from(*n), 0),
        Value::Numeric {
            scaled,
            scale,
            kind: NumericKind::Finite,
        } => (*scaled, u32::from(*scale)),
        Value::Numeric {
            kind: NumericKind::NaN,
            ..
        } => {
            let detail = if sub {
                "cannot subtract NaN from pg_lsn"
            } else {
                "cannot add NaN to pg_lsn"
            };
            return Some(Err(EvalError::TypeMismatch {
                detail: detail.into(),
            }));
        }
        Value::Numeric { .. } => {
            let detail = "cannot convert infinity to pg_lsn".into();
            return Some(Err(EvalError::TypeMismatch { detail }));
        }
        _ => return None,
    };
    let scaled = if sub { -scaled } else { scaled };
    Some(
        rounded(i128::from(base), scaled, scale)
            .map(Value::PgLsn)
            .ok_or_else(|| EvalError::TypeMismatch {
                detail: "pg_lsn out of range".into(),
            }),
    )
}

/// `base + scaled / 10^scale` rounded half away from zero, if it is a byte position.
fn rounded(base: i128, scaled: i128, scale: u32) -> Option<u64> {
    let Some(den) = 10i128.checked_pow(scale) else {
        // |scaled| / 10^scale is below 0.02: the position stays where it is
        return u64::try_from(base).ok();
    };
    let whole = base.checked_add(scaled / den)?;
    let frac = scaled % den;
    // as floor + f / den with 0 <= f < den
    let (floor, f) = if frac < 0 {
        (whole - 1, frac + den)
    } else {
        (whole, frac)
    };
    let half_or_more = f >= den - f;
    let n = if floor >= 0 {
        floor + i128::from(half_or_more)
    } else if floor == -1 && f > den - f {
        // above -0.5: rounds to 0
        0
    } else {
        return None;
    };
    u64::try_from(n).ok()
}

#[cfg(test)]
mod tests {
    use super::rounded;

    #[test]
    fn rounds_half_away_from_zero() {
        assert_eq!(rounded(0x48, 5, 1), Some(0x49));
        assert_eq!(rounded(0x48, -15, 1), Some(0x47));
        assert_eq!(rounded(0x48, -5, 1), Some(0x48));
        assert_eq!(rounded(0, -4, 1), Some(0));
        assert_eq!(rounded(0, -5, 1), None);
        assert_eq!(rounded(1, -14, 1), Some(0));
        assert_eq!(rounded(i128::from(u64::MAX), 4, 1), Some(u64::MAX));
        assert_eq!(rounded(i128::from(u64::MAX), 5, 1), None);
    }
}
