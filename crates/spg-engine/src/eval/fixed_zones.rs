//! A time zone string that is a fixed offset, read as PostgreSQL 18.6 reads
//! one: with POSIX's sign, west of Greenwich positive, whether bare
//! (`+05:30`, `+09`), after a name of three letters or more (`UTC+3`,
//! `XYZ+3`) or after a bracketed one (`<+09>-09`). `SET TIME ZONE` turns a
//! plain number into the bracketed form first, since there it means hours
//! east.

use alloc::string::String;

use spg_storage::Value;

/// The offset east of Greenwich and the abbreviation it shows, if named.
pub(crate) fn fixed_zone(z: &str) -> Option<(i64, Option<String>)> {
    let z = z.trim();
    if z.is_empty() || z.eq_ignore_ascii_case("utc") || z.eq_ignore_ascii_case("gmt") {
        return Some((0, Some(z.to_ascii_uppercase()).filter(|s| !s.is_empty())));
    }
    let (name, rest) = if let Some(r) = z.strip_prefix('<') {
        let (n, rest) = r.split_once('>')?;
        (Some(n), rest)
    } else {
        let letters = z.bytes().take_while(u8::is_ascii_alphabetic).count();
        match letters {
            0 => (None, z),
            1 | 2 => return None,
            n => (Some(&z[..n]), &z[n..]),
        }
    };
    let west = posix_offset_secs(rest)?;
    Some((-west * 1_000_000, name.map(String::from)))
}

/// `[+|-]hh[:mm[:ss]]`, in seconds.
fn posix_offset_secs(s: &str) -> Option<i64> {
    let (sign, digits) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => (1, s),
    };
    let mut parts = digits.split(':');
    let mut field = |max: i64| -> Option<Option<i64>> {
        let Some(p) = parts.next() else {
            return Some(None);
        };
        let ok = !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit());
        let v: i64 = p.parse().ok().filter(|v| ok && *v <= max)?;
        Some(Some(v))
    };
    let h = field(167)??;
    let m = field(59)?.unwrap_or(0);
    let sec = field(59)?.unwrap_or(0);
    if parts.next().is_some() {
        return None;
    }
    Some(sign * (h * 3600 + m * 60 + sec))
}

/// `SET TIME ZONE`'s reading of a plain number of hours east: the
/// bracketed POSIX form PostgreSQL stores and shows (`+9` is `<+09>-09`,
/// `5.5` is `<+05:30>-05:30`).
pub(crate) fn hours_east_as_zone(hours: &str) -> Option<String> {
    let t = hours.trim();
    let plain = !t.is_empty()
        && t.trim_start_matches(['+', '-'])
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'.');
    if !plain {
        return None;
    }
    let h: f64 = t.parse().ok()?;
    #[allow(clippy::cast_possible_truncation)]
    let minutes = (h * 60.0).round() as i64;
    Some(offset_zone(minutes * 60))
}

/// The bracketed zone for an offset `secs` east of Greenwich.
pub(crate) fn offset_zone(secs: i64) -> String {
    let a = secs.abs();
    let (h, m) = (a / 3600, a / 60 % 60);
    let digits = if m == 0 {
        alloc::format!("{h:02}")
    } else {
        alloc::format!("{h:02}:{m:02}")
    };
    let (east, west) = if secs < 0 { ('-', '+') } else { ('+', '-') };
    alloc::format!("<{east}{digits}>{west}{digits}")
}

/// `SET TIME ZONE INTERVAL 'text'` (written `v`): its bracketed zone.
pub(crate) fn interval_as_zone(v: &str, text: &str) -> Result<String, crate::EngineError> {
    let refused = |detail: &str| {
        let detail = if detail.is_empty() {
            String::new()
        } else {
            alloc::format!("\nDETAIL:  {detail}")
        };
        crate::EngineError::Unsupported(alloc::format!(
            "invalid value for parameter \"TimeZone\": \"{v}\"{detail}"
        ))
    };
    match super::cast_value(
        Value::text(String::from(text)),
        spg_sql::ast::CastTarget::Interval,
    ) {
        Ok(Value::Interval { months, .. }) if months != 0 => {
            Err(refused("Cannot specify months in time zone interval."))
        }
        Ok(Value::Interval { days, .. }) if days != 0 => {
            Err(refused("Cannot specify days in time zone interval."))
        }
        Ok(Value::Interval { micros, .. }) => Ok(offset_zone(micros / 1_000_000)),
        _ => Err(refused("")),
    }
}

/// `SET TIME ZONE`'s value when it is a fixed offset: a plain number or an
/// `INTERVAL '…'` as hours east, in the bracketed form; a POSIX offset as
/// written, refused when it has seconds. `None` for a named zone.
pub(crate) fn session_fixed_zone(v: &str) -> Option<Result<String, crate::EngineError>> {
    if let Some(zone) = hours_east_as_zone(v) {
        return Some(Ok(zone));
    }
    if let Some(text) = v
        .strip_prefix("INTERVAL '")
        .and_then(|r| r.strip_suffix('\''))
    {
        return Some(interval_as_zone(v, text));
    }
    let (east, _) = fixed_zone(v)?;
    Some(if east % 60_000_000 == 0 {
        Ok(String::from(v))
    } else {
        Err(crate::EngineError::Raised {
            sqlstate: "22023".into(),
            message: alloc::format!(
                "time zone \"{v}\" appears to use leap seconds\nDETAIL:  PostgreSQL does not \
                 support leap seconds."
            ),
        })
    })
}
