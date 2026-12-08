//! A fractional amount of one interval unit, read as PostgreSQL 18.6 reads it.

const DAY_US: f64 = 86_400_000_000.0;

/// `[+-]digits.digits` as its whole part and its fraction, both carrying the sign; None for
/// any other spelling, which the older reader takes.
pub(super) fn split(text: &str) -> Option<(i64, f64)> {
    let negative = text.starts_with('-');
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    let (whole, frac) = digits.split_once('.')?;
    let all_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.len() + frac.len() == 0 || !all_digits(whole) || !all_digits(frac) {
        return None;
    }
    let whole: i64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let frac: f64 = alloc::format!("0.{frac}0").parse().ok()?;
    Some(if negative {
        (-whole, -frac)
    } else {
        (whole, frac)
    })
}

/// Adds `whole` and `frac` of `unit` (a canonical unit name) to the fields. The whole part is
/// exact; the fraction is scaled to the unit as a double and what its microseconds leave over
/// rounds an exact half toward zero, a fraction of a week or a month passing whole days first.
/// A fraction of a year or a longer unit is whole months, rounded half to even.
pub(super) fn add(
    (whole, frac): (i64, f64),
    unit: &str,
    (months, days, micros): (&mut i32, &mut i32, &mut i64),
) -> Option<()> {
    let small = |per: i64, micros: &mut i64| -> Option<()> {
        *micros = micros
            .checked_add(whole.checked_mul(per)?)?
            .checked_add(fraction_micros(frac, per as f64))?;
        Some(())
    };
    let whole32 = || i32::try_from(whole).ok();
    let in_days = |scale: f64, days: &mut i32, micros: &mut i64| -> Option<()> {
        let d = frac * scale;
        #[allow(clippy::cast_possible_truncation)]
        let extra = d as i32;
        *days = days.checked_add(extra)?;
        *micros = micros.checked_add(fraction_micros(d - f64::from(extra), DAY_US))?;
        Some(())
    };
    let in_months = |per: i32, months: &mut i32| -> Option<()> {
        let extra = round_half_even(frac * f64::from(per / 12) * 12.0);
        *months = months
            .checked_add(whole32()?.checked_mul(per)?)?
            .checked_add(i32::try_from(extra).ok()?)?;
        Some(())
    };
    match unit {
        "microsecond" => small(1, micros),
        "millisecond" => small(1_000, micros),
        "second" => small(1_000_000, micros),
        "minute" => small(60_000_000, micros),
        "hour" => small(3_600_000_000, micros),
        "day" => {
            *days = days.checked_add(whole32()?)?;
            *micros = micros.checked_add(fraction_micros(frac, DAY_US))?;
            Some(())
        }
        "week" => {
            *days = days.checked_add(whole32()?.checked_mul(7)?)?;
            in_days(7.0, days, micros)
        }
        "month" => {
            *months = months.checked_add(whole32()?)?;
            in_days(30.0, days, micros)
        }
        "year" => in_months(12, months),
        "decade" => in_months(120, months),
        "century" => in_months(1_200, months),
        "millennium" => in_months(12_000, months),
        _ => None,
    }
}

/// `frac` of a unit `scale` microseconds long, the part below a microsecond rounded with an
/// exact half toward zero.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn fraction_micros(frac: f64, scale: f64) -> i64 {
    let us = frac * scale;
    let whole = us as i64;
    let rest = us - whole as f64;
    whole + i64::from(rest > 0.5) - i64::from(rest < -0.5)
}

/// `x` rounded to the nearest integer, an exact half to the even one.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn round_half_even(x: f64) -> i64 {
    let whole = x as i64;
    let rest = x - whole as f64;
    let odd = whole % 2 != 0;
    if rest > 0.5 || (rest == 0.5 && odd) {
        whole + 1
    } else if rest < -0.5 || (rest == -0.5 && odd) {
        whole - 1
    } else {
        whole
    }
}
