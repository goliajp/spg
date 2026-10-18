//! `timeofday()`: the wall clock now, as PostgreSQL 18.6 spells it in the
//! session zone (`Sun Oct 18 10:57:46.061532 2026 JST`); a zone given as an
//! offset has no abbreviation, and the field is left empty.

use alloc::string::String;

use spg_storage::Value;

use super::EvalContext;

pub(super) fn timeofday(ctx: &EvalContext<'_>) -> Value<'static> {
    const DAY: i64 = 86_400_000_000;
    // 1970-01-01 was a Thursday
    const DOW: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MON: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // with no host clock, the 2020-01-01 anchor `age()` reads too
    const ANCHOR_2020_UTC: i64 = 1_577_836_800_000_000;
    let now = ctx.clock.map_or(ANCHOR_2020_UTC, |c| c());
    let local = now.saturating_add(ctx.session_tz_offset_at(now));
    let days = local.div_euclid(DAY);
    let us = local.rem_euclid(DAY);
    let (y, m, d) = super::civil_from_days(i32::try_from(days).unwrap_or(0));
    let secs = us / 1_000_000;
    let abbr = match ctx.session_zone() {
        None => String::from("UTC"),
        Some(z) if z.eq_ignore_ascii_case("utc") || z.eq_ignore_ascii_case("gmt") => {
            z.to_ascii_uppercase()
        }
        Some(_) => ctx.session_tz_abbrev_at(now).unwrap_or_default(),
    };
    Value::text(alloc::format!(
        "{} {} {d:02} {:02}:{:02}:{:02}.{:06} {y} {abbr}",
        DOW[usize::try_from(days.rem_euclid(7)).unwrap_or(0)],
        MON[usize::try_from(m).unwrap_or(1).saturating_sub(1)],
        secs / 3600,
        secs / 60 % 60,
        secs % 60,
        us % 1_000_000,
    ))
}
