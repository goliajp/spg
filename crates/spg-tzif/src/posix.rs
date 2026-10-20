//! POSIX TZ rules (`EST5EDT,M3.2.0,M11.1.0`, `JST-9`): a TZif file's footer,
//! and a time-zone name no zone file has, as PostgreSQL reads one.

use super::{LocalType, Zone};

// ---- POSIX TZ rule (footer) evaluation ----

/// Day-of-year rule for a DST boundary.
#[derive(Debug, Clone, Copy)]
pub(crate) enum TzRuleDay {
    /// `Jn` — Julian day 1..365, February 29 never counted.
    JulianNoLeap(u16),
    /// `n` — zero-based day 0..365, Feb 29 counted in leap years.
    ZeroBased(u16),
    /// `Mm.w.d` — month 1..12, week 1..5 (5 = last), weekday 0=Sunday.
    MonthWeekDay(u8, u8, u8),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TzRule {
    day: TzRuleDay,
    /// Local seconds after midnight at which the change occurs
    /// (default 02:00:00; RFC 8536 v3 allows -167h..167h).
    at_local_secs: i64,
}

#[derive(Debug)]
pub(crate) struct PosixTz {
    pub(crate) std: LocalType,
    pub(crate) std_name: String,
    pub(crate) dst: Option<(LocalType, String, TzRule, TzRule)>,
}

impl PosixTz {
    /// Parse `EST5EDT,M3.2.0,M11.1.0` / `JST-9` / `<+0545>-5:45` forms.
    pub(crate) fn parse(s: &str) -> Option<Self> {
        let mut rest = s;
        let std_name = take_name(&mut rest)?.to_string();
        let std_off_west = take_offset(&mut rest)?;
        let std = LocalType {
            utoff_secs: -std_off_west,
            is_dst: false,
        };
        if rest.is_empty() {
            return Some(Self {
                std,
                std_name,
                dst: None,
            });
        }
        let dst_name = take_name(&mut rest)?.to_string();
        // DST offset defaults to one hour ahead of standard.
        let dst_off_secs = if rest.starts_with(',') || rest.is_empty() {
            std.utoff_secs + 3600
        } else {
            -take_offset(&mut rest)?
        };
        let dst = LocalType {
            utoff_secs: dst_off_secs,
            is_dst: true,
        };
        if !rest.starts_with(',') {
            return None; // DST named but no rules — not representable
        }
        rest = &rest[1..];
        let (start, r2) = take_rule(rest)?;
        if !r2.starts_with(',') {
            return None;
        }
        let (end, r3) = take_rule(&r2[1..])?;
        if !r3.is_empty() {
            return None;
        }
        Some(Self {
            std,
            std_name,
            dst: Some((dst, dst_name, start, end)),
        })
    }

    pub(crate) fn type_and_abbr_at_utc(&self, utc_secs: i64) -> (LocalType, &str) {
        let Some((dst, dst_name, start, end)) = &self.dst else {
            return (self.std, &self.std_name);
        };
        let year = civil_from_days(utc_secs.div_euclid(86_400)).0;
        // Boundary instants in UTC for this year: the start rule is
        // read on the standard clock, the end rule on the DST clock.
        let start_utc = rule_utc(start, year, self.std.utoff_secs);
        let end_utc = rule_utc(end, year, dst.utoff_secs);
        let in_dst = if start_utc <= end_utc {
            // Northern hemisphere: DST inside the year.
            utc_secs >= start_utc && utc_secs < end_utc
        } else {
            // Southern hemisphere: DST wraps the new year.
            utc_secs >= start_utc || utc_secs < end_utc
        };
        if in_dst {
            (*dst, dst_name)
        } else {
            (self.std, &self.std_name)
        }
    }
}

pub(crate) fn take_name<'a>(rest: &mut &'a str) -> Option<&'a str> {
    if let Some(stripped) = rest.strip_prefix('<') {
        let end = stripped.find('>')?;
        let name = &stripped[..end];
        *rest = &stripped[end + 1..];
        return Some(name);
    }
    let n = rest
        .find(|c: char| !(c.is_ascii_alphabetic()))
        .unwrap_or(rest.len());
    if n < 3 {
        return None;
    }
    let (name, r) = rest.split_at(n);
    *rest = r;
    Some(name)
}

/// `[+|-]hh[:mm[:ss]]` — POSIX sign convention: positive is WEST.
pub(crate) fn take_offset(rest: &mut &str) -> Option<i64> {
    let mut chars = rest.char_indices().peekable();
    let mut neg = false;
    if let Some(&(_, c)) = chars.peek()
        && (c == '+' || c == '-')
    {
        neg = c == '-';
        chars.next();
    }
    let mut fields = [0i64; 3];
    let mut fi = 0usize;
    let mut any = false;
    let mut consumed = 0usize;
    while let Some(&(i, c)) = chars.peek() {
        if c.is_ascii_digit() {
            fields[fi] = fields[fi] * 10 + i64::from(c as u8 - b'0');
            any = true;
            consumed = i + c.len_utf8();
            chars.next();
        } else if c == ':' && fi < 2 && any {
            fi += 1;
            consumed = i + 1;
            chars.next();
        } else {
            break;
        }
    }
    if !any {
        return None;
    }
    *rest = &rest[consumed..];
    let secs = fields[0] * 3600 + fields[1] * 60 + fields[2];
    Some(if neg { -secs } else { secs })
}

pub(crate) fn take_rule(s: &str) -> Option<(TzRule, &str)> {
    let mut rest = s;
    let day = if let Some(r) = rest.strip_prefix('M') {
        let (m, r) = take_num(r)?;
        let r = r.strip_prefix('.')?;
        let (w, r) = take_num(r)?;
        let r = r.strip_prefix('.')?;
        let (d, r) = take_num(r)?;
        rest = r;
        TzRuleDay::MonthWeekDay(
            u8::try_from(m).ok()?,
            u8::try_from(w).ok()?,
            u8::try_from(d).ok()?,
        )
    } else if let Some(r) = rest.strip_prefix('J') {
        let (n, r) = take_num(r)?;
        rest = r;
        TzRuleDay::JulianNoLeap(u16::try_from(n).ok()?)
    } else {
        let (n, r) = take_num(rest)?;
        rest = r;
        TzRuleDay::ZeroBased(u16::try_from(n).ok()?)
    };
    let at_local_secs = if let Some(r) = rest.strip_prefix('/') {
        let mut rr = r;
        let secs = take_offset(&mut rr)?; // reuses hh[:mm[:ss]] with sign
        rest = rr;
        secs
    } else {
        2 * 3600
    };
    Some((TzRule { day, at_local_secs }, rest))
}

pub(crate) fn take_num(s: &str) -> Option<(u32, &str)> {
    let n = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    if n == 0 {
        return None;
    }
    Some((s[..n].parse().ok()?, &s[n..]))
}

/// UTC instant of a rule boundary in `year`, where the rule's local
/// clock runs at `local_off_secs` east of UTC.
pub(crate) fn rule_utc(rule: &TzRule, year: i32, local_off_secs: i64) -> i64 {
    let day = match rule.day {
        TzRuleDay::JulianNoLeap(n) => {
            // Day 1..365, Feb 29 never counted: day 60 is always Mar 1.
            let n = i64::from(n);
            let jan1 = days_from_civil(year, 1, 1);
            let feb28 = days_from_civil(year, 2, 28);
            let offset_within = n - 1;
            let d = jan1 + offset_within;
            if d > feb28 && is_leap(year) { d + 1 } else { d }
        }
        TzRuleDay::ZeroBased(n) => days_from_civil(year, 1, 1) + i64::from(n),
        TzRuleDay::MonthWeekDay(m, w, dow) => month_week_day(year, m, w, dow),
    };
    day * 86_400 + rule.at_local_secs - local_off_secs
}

/// Day count (unix epoch days) of the `w`-th (5 = last) `dow`
/// (0 = Sunday) of month `m` in `year`.
pub(crate) fn month_week_day(year: i32, m: u8, w: u8, dow: u8) -> i64 {
    let first = days_from_civil(year, u32::from(m), 1);
    // 1970-01-01 (day 0) was a Thursday = weekday 4 (Sunday = 0).
    let first_dow = (first + 4).rem_euclid(7);
    let mut day = first + (i64::from(dow) - first_dow).rem_euclid(7);
    let days_in = i64::from(days_in_month(year, u32::from(m)));
    let mut count = 1u8;
    while count < w && day + 7 < first + days_in {
        day += 7;
        count += 1;
    }
    day
}

// ---- Civil-calendar helpers (Howard Hinnant's algorithms, as used
// throughout SPG) ----

pub(crate) fn is_leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub(crate) fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

pub(crate) fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y_adj = if m <= 2 {
        i64::from(y) - 1
    } else {
        i64::from(y)
    };
    let era = y_adj.div_euclid(400);
    let yoe = y_adj - era * 400;
    let doy = i64::from((153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1);
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(crate) fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}

/// The zone a name no zone file has stands for, as PostgreSQL 18.6 reads
/// it, with the name it is shown by: a POSIX TZ string, upper-cased, a
/// daylight-saving name without rules taking the US ones (`EST5EDT`).
pub(crate) fn posix_zone(name: &str) -> Option<(String, Zone)> {
    let upper = name.to_ascii_uppercase();
    let rule = PosixTz::parse(&upper).or_else(|| PosixTz::parse(&with_default_rules(&upper)?))?;
    let zone = Zone {
        transitions: Vec::new(),
        type_idx: Vec::new(),
        types: vec![rule.std],
        abbrs: vec![rule.std_name.clone()],
        first: rule.std,
        first_abbr: rule.std_name.clone(),
        footer: Some(rule),
    };
    Some((upper, zone))
}

/// `name` with the default daylight-saving rules, when it names no rules.
fn with_default_rules(name: &str) -> Option<String> {
    (!name.contains(',')).then(|| format!("{name},M3.2.0,M11.1.0"))
}
