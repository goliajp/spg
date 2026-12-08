//! Time-zone abbreviations in a datetime, as PostgreSQL 18 reads them: the
//! session zone's own designations first, then the `Default` set, where an
//! abbreviation is either a fixed offset or tied to a zone whose rules say
//! what it meant at the date (`MSK` was +04 in 2012). `pg_timezone_abbrevs`
//! lists the same set.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Row, Value};

use crate::tz_abbrev_default::DEFAULT;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Meaning {
    /// A UTC offset in seconds, and whether it is daylight time.
    Fixed(i64, bool),
    /// What the zone's rules say the abbreviation meant at the date.
    Zone(&'static str),
}

fn default_entry(abbr: &str) -> Option<(&'static str, Meaning)> {
    let up = abbr.to_ascii_uppercase();
    let i = DEFAULT
        .binary_search_by(|(a, _)| (*a).cmp(up.as_str()))
        .ok()?;
    Some(DEFAULT[i])
}

fn meaning_at(abbr: &str, m: Meaning, at_micros: i64) -> Option<(i64, bool)> {
    match m {
        Meaning::Fixed(secs, dst) => Some((secs, dst)),
        Meaning::Zone(zone) => crate::host::tz_abbrev_meaning(zone, abbr, at_micros, true),
    }
}

/// What `abbr` means at `at_micros` — (UTC offset in seconds, daylight
/// time) — with `session_zone` the session's TimeZone. A local reading
/// serves for the instant, as PostgreSQL's does.
pub(crate) fn resolve(
    abbr: &str,
    at_micros: i64,
    session_zone: Option<&str>,
) -> Option<(i64, bool)> {
    if !abbr.bytes().next().is_some_and(|b| b.is_ascii_alphabetic()) || abbr.contains('/') {
        return None;
    }
    if let Some(m) = session_meaning(abbr, at_micros, session_zone) {
        return Some(m);
    }
    let (_, m) = default_entry(abbr)?;
    meaning_at(abbr, m, at_micros)
}

/// What `abbr` means as one of the session zone's own designations, which
/// come before any other reading of the name, `UTC` and `GMT` included: in
/// a session on `UTC+3`, `UTC` is three hours west.
pub(crate) fn session_meaning(
    abbr: &str,
    at_micros: i64,
    session_zone: Option<&str>,
) -> Option<(i64, bool)> {
    if !abbr.bytes().next().is_some_and(|b| b.is_ascii_alphabetic()) || abbr.contains('/') {
        return None;
    }
    crate::host::tz_abbrev_meaning(session_zone?, abbr, at_micros, false)
}

/// The rows of `pg_timezone_abbrevs` at `now_micros`: the `Default` set and
/// the session zone's designations, the zone's meaning winning.
pub(crate) fn view_rows(now_micros: i64, session_zone: Option<&str>) -> Vec<Row<'static>> {
    part_rows(now_micros, session_zone, true, true)
}

/// The abbreviations the session zone has used (`pg_timezone_abbrevs_zone()`),
/// the default list (`pg_timezone_abbrevs_abbrevs()`), or both, the zone's
/// meaning winning, as `pg_timezone_abbrevs` shows them.
pub(crate) fn part_rows(
    now_micros: i64,
    session_zone: Option<&str>,
    defaults: bool,
    zone: bool,
) -> Vec<Row<'static>> {
    let mut rows: BTreeMap<String, (i64, bool)> = BTreeMap::new();
    for &(abbr, m) in DEFAULT.iter().filter(|_| defaults) {
        if let Some(v) = meaning_at(abbr, m, now_micros) {
            rows.insert(String::from(abbr), v);
        }
    }
    if let Some(z) = session_zone.filter(|_| zone) {
        for abbr in crate::host::tz_zone_abbrevs(z) {
            if let Some(v) = crate::host::tz_abbrev_meaning(z, &abbr, now_micros, false) {
                rows.insert(abbr, v);
            }
        }
    }
    let interval = |secs: i64| Value::Interval {
        months: 0,
        days: 0,
        micros: secs * 1_000_000,
        kind: spg_storage::IntervalKind::Finite,
    };
    rows.into_iter()
        .map(|(abbr, (secs, dst))| {
            Row::new(alloc::vec![
                Value::text(abbr),
                interval(secs),
                Value::Bool(dst)
            ])
        })
        .collect()
}

/// The instant `'<timestamp> <zone>'` names, the zone a name or an
/// abbreviation (the session zone's own first).
pub(crate) fn zoned_text_instant(
    s: &str,
    coercion: Option<&crate::eval::SessionCoercion>,
) -> Option<i64> {
    let order = coercion.map_or(crate::eval::DateOrder::Mdy, |c| c.order);
    let session = coercion.and_then(|c| c.zone.as_deref());
    // the session zone's own designation, even one read without help (`UTC`)
    if let Some((head, tail)) = s.trim_end().rsplit_once(' ')
        && session.is_some()
        && let Some(wall) = crate::eval::wall_reading(head.trim(), order)
        && let Some((secs, _)) = session_meaning(tail, wall, session)
    {
        return Some(wall - secs * 1_000_000);
    }
    let (wall, zone) = crate::eval::split_trailing_zone_name(s, order)?;
    crate::eval::zone_local_to_utc_with(zone, wall, crate::host::tz_localize(), session).ok()
}
