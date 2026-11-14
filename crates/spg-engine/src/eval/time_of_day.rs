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

/// A timetz read from text without an offset takes the session zone's
/// offset at the statement's time.
pub(super) fn session_timetz(
    v: &Value<'_>,
    target: &spg_sql::ast::CastTarget,
    ctx: &EvalContext<'_>,
) -> Option<Value<'static>> {
    let (spg_sql::ast::CastTarget::Named(n), Value::Text(s)) = (target, v) else {
        return None;
    };
    if crate::conversions::type_name_to_data_type(n) != Some(spg_storage::DataType::TimeTz)
        || crate::conversions::parse_timetz_str(s).is_some()
    {
        return None;
    }
    let us = crate::conversions::parse_time_str(s.trim())?;
    let now = ctx.clock.map_or(0, |c| c());
    let offset_secs = i32::try_from(ctx.session_tz_offset_at(now) / 1_000_000).ok()?;
    Some(Value::TimeTz { us, offset_secs })
}

/// [`session_timetz`] for text assigned to a timetz column.
pub(super) fn assigned_timetz(s: &str, c: &super::SessionCoercion) -> Option<Value<'static>> {
    if crate::conversions::parse_timetz_str(s).is_some() {
        return None;
    }
    let us = crate::conversions::parse_time_str(s.trim())?;
    let now = crate::clock::stmt_start_micros().unwrap_or(0);
    let offset_secs = i32::try_from((c.utc_to_wall(now)? - now) / 1_000_000).ok()?;
    Some(Value::TimeTz { us, offset_secs })
}
