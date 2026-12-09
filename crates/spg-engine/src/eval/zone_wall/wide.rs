//! A timestamptz's local wall clock past an i64: an instant near SPG's last one reads, in a zone
//! east of UTC, a clock the i64 cannot hold (`294247-01-10 13:00` in Tokyo). The clock is read
//! 2000 years earlier, which keeps its date, weekday, ISO week and every calendar unit up to the
//! millennium, and the years are given back where a field counts them.

use spg_sql::ast::ExtractField;
use spg_storage::{NumericKind, Value};

use super::CYCLE;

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
    let per = match field {
        _ if years == 0 => return v,
        ExtractField::Year | ExtractField::Isoyear => 1,
        ExtractField::Decade => 10,
        ExtractField::Century => 100,
        ExtractField::Millennium => 1000,
        _ => return v,
    };
    match v {
        Value::Numeric {
            scaled,
            scale,
            kind: NumericKind::Finite,
        } => Value::Numeric {
            scaled: scaled + years / per * 10i128.pow(u32::from(scale)),
            scale,
            kind: NumericKind::Finite,
        },
        Value::Float(f) => Value::Float(f + (years / per) as f64),
        other => other,
    }
}
