//! A wall clock as text, which may lie past an i64.

use alloc::format;
use alloc::string::String;

use super::super::{MONTH_ABBR, civil_from_days};
use super::{
    DateOrder, DateStyleKind, RenderStyle, dow_abbr, format_date_styled, hms_from_day_micros,
};

/// A finite wall clock, which may lie past an i64 (an instant near the end of the range read
/// east of UTC), in `style` or ISO.
pub(crate) fn format_wall_wide(wall: i128, style: Option<&RenderStyle>) -> String {
    const MICROS_PER_DAY: i128 = 86_400_000_000;
    let days = wall.div_euclid(MICROS_PER_DAY);
    let day_micros = wall.rem_euclid(MICROS_PER_DAY) as i64;
    let day_i32 = i32::try_from(days).unwrap_or(i32::MAX);
    let Some(style) = style.filter(|s| s.date_style != DateStyleKind::Iso) else {
        return iso_wall(day_i32, day_micros);
    };
    let hms = hms_from_day_micros(day_micros);
    match style.date_style {
        DateStyleKind::Iso => iso_wall(day_i32, day_micros),
        DateStyleKind::German | DateStyleKind::Sql => {
            // format_date_styled carries the BC suffix on the date part;
            // move it after the time to match PG.
            let d = format_date_styled(day_i32, style);
            match d.strip_suffix(" BC") {
                Some(base) => format!("{base} {hms} BC"),
                None => format!("{d} {hms}"),
            }
        }
        DateStyleKind::Postgres => {
            let (y, m, d) = civil_from_days(day_i32);
            let (y, bc) = if y <= 0 { (1 - y, " BC") } else { (y, "") };
            let mon = MONTH_ABBR[(m as usize).saturating_sub(1).min(11)];
            let dow = dow_abbr(day_i32);
            if style.date_order == DateOrder::Dmy {
                format!("{dow} {d} {mon} {hms} {y:04}{bc}")
            } else {
                format!("{dow} {mon} {d} {hms} {y:04}{bc}")
            }
        }
    }
}

/// ISO's `YYYY-MM-DD HH:MM:SS[.ffffff][ BC]` for a day and the time into it.
fn iso_wall(day_i32: i32, day_micros: i64) -> String {
    let (y, m, d) = civil_from_days(day_i32);
    // v7.39 (GUC knife 6, BC) — " BC" trails the TIME part in PG.
    let (y, bc) = if y <= 0 { (1 - y, " BC") } else { (y, "") };
    let secs = day_micros / 1_000_000;
    let frac = day_micros % 1_000_000;
    let hh = secs / 3600;
    let mm = (secs / 60) % 60;
    let ss = secs % 60;
    if frac == 0 {
        format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}{bc}")
    } else {
        // Strip trailing zeros from the 6-digit fractional component.
        let raw = format!("{frac:06}");
        let trimmed = raw.trim_end_matches('0');
        format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}.{trimmed}{bc}")
    }
}
