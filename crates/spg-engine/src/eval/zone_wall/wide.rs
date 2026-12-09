//! A timestamptz's local wall clock past an i64: an instant near SPG's last one reads, in a zone
//! east of UTC, a clock the i64 cannot hold (`294247-01-10 13:00` in Tokyo). The clock is read
//! 2000 years earlier, which keeps its date, weekday, ISO week and every calendar unit up to the
//! millennium, and the years are given back where a field counts them.

use spg_sql::ast::ExtractField;
use spg_storage::{NumericKind, Value};

use super::{CYCLE, DAY};

/// Five 400-year cycles, 2000 years.
const SHIFT: i128 = 5 * CYCLE;
const SHIFT_YEARS: i128 = 2000;

/// The wall clock `t` shows `off` micros east of UTC, as an i64 and the years taken off it to fit
/// (0, or 2000). An infinity stays one; a statement a release before 9.2.0 logged reads the
/// clock saturating at the i64's end as it did.
pub(crate) fn local_wall(t: i64, off: i64) -> (i64, i128) {
    if t == i64::MAX || t == i64::MIN || crate::replay_mode::older_release() {
        return (t.saturating_add(off), 0);
    }
    let wall = i128::from(t) + i128::from(off);
    match i64::try_from(wall) {
        Ok(w) if w != i64::MAX && w != i64::MIN => (w, 0),
        _ => ((wall - SHIFT) as i64, SHIFT_YEARS),
    }
}

/// A wall clock read `years` earlier by `local_wall`, put back.
pub(crate) fn restore_wall(wall: i64, years: i128) -> i128 {
    i128::from(wall) + if years == 0 { 0 } else { SHIFT }
}

/// An extracted field of a clock read `years` earlier, with the years given back.
pub(crate) fn restore_field(
    field: &ExtractField,
    v: Value<'static>,
    years: i128,
) -> Value<'static> {
    let add = match field {
        _ if years == 0 => return v,
        ExtractField::Year | ExtractField::Isoyear => years,
        ExtractField::Decade => years / 10,
        ExtractField::Century => years / 100,
        ExtractField::Millennium => years / 1000,
        ExtractField::Julian => SHIFT / i128::from(DAY),
        _ => return v,
    };
    match v {
        Value::Numeric {
            scaled,
            scale,
            kind: NumericKind::Finite,
        } => Value::Numeric {
            scaled: scaled + add * 10i128.pow(u32::from(scale)),
            scale,
            kind: NumericKind::Finite,
        },
        Value::Float(f) => Value::Float(f + add as f64),
        other => other,
    }
}

/// `to_char(t, fmt)` on the clock `off` micros east of UTC, `abbrev` naming the zone; the clock
/// may lie past an i64 (matches PG18 behavior: the last instant in Tokyo is `294247-01-10
/// 13:00:54.775806 JST`). A statement a release before 9.2.0 logged read the clock saturating
/// at the i64's end.
pub(crate) fn to_char_local(
    t: i64,
    off: i64,
    abbrev: &str,
    fmt: Value<'static>,
) -> Result<Value<'static>, crate::eval::EvalError> {
    let finite = t != i64::MAX && t != i64::MIN;
    match &fmt {
        Value::Text(f) if finite && !crate::replay_mode::older_release() => {
            let wall = i128::from(t) + i128::from(off);
            let day = i128::from(DAY);
            let (days, micros) = (wall.div_euclid(day) as i32, wall.rem_euclid(day) as i64);
            crate::eval::strings::to_char_days(days, micros, f, Some((abbrev, off)))
        }
        _ => crate::eval::strings::to_char_in_zone(
            &[Value::Timestamp(t.saturating_add(off)), fmt],
            Some((abbrev, off)),
        ),
    }
}
