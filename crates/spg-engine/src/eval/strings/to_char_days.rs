//! `to_char` of a day and a clock: the date and time template fields.

use alloc::string::String;
use core::fmt::Write as _;

use spg_storage::Value;

use super::super::{EvalError, MONTH_ABBR, MONTH_FULL, civil_from_days, days_from_civil};
use super::{
    DAY_ABBR, DAY_FULL, MONTH_ROMAN, cased_name, group_thousands, ordinal_suffix, zone_hours,
    zone_minutes,
};

/// Every field a template can name, of one day and clock.
struct Clock {
    y: i32,
    mo: u32,
    d: u32,
    hh24: u32,
    hh12: u32,
    mi: u32,
    ss: u32,
    ms: u32,
    us: u32,
    dow_mon0: usize,
    day_of_year: i64,
    iso_week: i64,
    iso_year: i64,
    quarter: i64,
    week_of_year: i64,
    week_of_month: i64,
    dow_sun1: i64,
    iso_dow: i64,
    julian: i64,
    century: i64,
    // year fields render the era year: astronomical -43 is 44 BC and prints 0044
    disp_y: i64,
}

impl Clock {
    fn new(days: i32, day_micros: i64) -> Self {
        let (y, mo, d) = civil_from_days(days);
        let secs = day_micros / 1_000_000;
        let frac = day_micros % 1_000_000;
        // `secs` in [0, 86400) and `frac` in [0, 1_000_000) fit in u32
        let hh24 = u32::try_from(secs / 3600).unwrap_or(0);
        // 1970-01-01 was a Thursday (index 3 in a Monday=0 week)
        let dow_mon0 = usize::try_from((i64::from(days) + 3).rem_euclid(7)).unwrap_or(0);
        let day_of_year = i64::from(days - days_from_civil(y, 1, 1)) + 1;
        let (iso_week, iso_year) = super::super::datetime::iso_week_and_year(days, y);
        Self {
            y,
            mo,
            d,
            hh24,
            hh12: if hh24 % 12 == 0 { 12 } else { hh24 % 12 },
            mi: u32::try_from((secs / 60) % 60).unwrap_or(0),
            ss: u32::try_from(secs % 60).unwrap_or(0),
            ms: u32::try_from(frac / 1_000).unwrap_or(0),
            us: u32::try_from(frac).unwrap_or(0),
            dow_mon0,
            day_of_year,
            iso_week,
            iso_year,
            quarter: i64::from((mo - 1) / 3) + 1,
            week_of_year: (day_of_year - 1) / 7 + 1,
            week_of_month: i64::from((d - 1) / 7) + 1,
            dow_sun1: (i64::from(days) + 4).rem_euclid(7) + 1,
            iso_dow: (dow_mon0 as i64) + 1,
            julian: i64::from(days) + 2_440_588,
            century: if y > 0 {
                i64::from((y - 1) / 100) + 1
            } else {
                i64::from(y / 100) - 1
            },
            disp_y: if y <= 0 {
                1 - i64::from(y)
            } else {
                i64::from(y)
            },
        }
    }

    fn bc(&self) -> bool {
        self.y <= 0
    }
}

/// What one template field writes.
enum Piece {
    /// a number zero-padded to the width unless `FM` precedes it; a following `TH` names its ordinal
    Num(i64, usize),
    Text(String),
}

/// The keyword at the start of `rest`, in upper case or (unless `older`) lower case.
fn kw(rest: &[u8], word: &[u8], older: bool) -> bool {
    rest.starts_with(word)
        || !older
            && rest.len() >= word.len()
            && rest
                .iter()
                .zip(word)
                .all(|(r, w)| *r == w.to_ascii_lowercase())
}

/// A `FM` or `TM` prefix at the start of `rest`: whether it is `FM`. A release before 9.2.0 knew
/// `FM` only in upper case and `TM` in any.
fn prefix(rest: &[u8], older: bool) -> Option<bool> {
    let two = rest.get(..2)?;
    match two {
        b"FM" => Some(true),
        b"fm" if !older => Some(true),
        b"TM" | b"tm" => Some(false),
        _ if older && two.eq_ignore_ascii_case(b"TM") => Some(false),
        _ => None,
    }
}

/// `to_char` of the clock `day_micros` into the day `days`, with `zone` for the zone tokens.
pub(in crate::eval) fn to_char_days(
    days: i32,
    day_micros: i64,
    fmt: &str,
    zone: Option<(&str, i64)>,
) -> Result<Value<'static>, EvalError> {
    // a statement a release before 9.2.0 logged read the template as that release did
    let older = crate::replay_mode::older_release();
    let c = Clock::new(days, day_micros);
    let mut out = String::with_capacity(fmt.len() + 8);
    let bytes = fmt.as_bytes();
    let mut i = 0;
    let (mut fm, mut tm) = (false, false);
    // the number the field before wrote, which a `TH` right after it names the ordinal of
    let mut last_num: Option<i64> = None;
    while i < bytes.len() {
        let rest = &bytes[i..];
        // a prefix modifies the field right after it; since 9.2.0 it is dropped when none follows
        // and the text after it is read as text (`FMFMDD` writes `FM05`)
        let prefixed = prefix(rest, older);
        if let Some(is_fm) = prefixed {
            fm |= is_fm;
            tm |= !is_fm;
            i += 2;
            if older {
                continue;
            }
        }
        let rest = &bytes[i..];
        if rest.is_empty() {
            break;
        }
        // double-quoted text is written without its quotes
        if bytes[i] == b'"' {
            let start = i + 1;
            i = start;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            out.push_str(&fmt[start..i]);
            i += usize::from(i < bytes.len());
            fm &= older;
            tm &= older;
            continue;
        }
        let pending = last_num.take();
        let ordinal = pending.filter(|_| rest.starts_with(b"TH") || rest.starts_with(b"th"));
        let field = match ordinal {
            Some(n) => {
                let suf = ordinal_suffix(i128::from(n));
                let upper = rest.starts_with(b"TH");
                Some((
                    Piece::Text(if upper {
                        suf.to_ascii_uppercase()
                    } else {
                        suf.into()
                    }),
                    2,
                ))
            }
            None => (!older && kw(rest, b"FX", false))
                .then(|| (Piece::Text(String::new()), 2))
                .or_else(|| field_at(rest, &c, zone, fm || tm, older)),
        };
        let Some((piece, consumed)) = field else {
            out.push(bytes[i] as char);
            i += 1;
            // a release before 9.2.0 kept the prefix across text
            fm &= older;
            tm &= older;
            continue;
        };
        match piece {
            Piece::Num(v, width) => {
                let _ = if fm {
                    write!(out, "{v}")
                } else {
                    write!(out, "{v:0width$}")
                };
                last_num = Some(v);
            }
            Piece::Text(s) => out.push_str(&s),
        }
        fm = false;
        tm = false;
        i += consumed;
    }
    Ok(Value::text(out))
}

/// The field at the start of `rest` and the bytes its keyword takes; `natural` writes a name at
/// its own width rather than blank-padded.
fn field_at(
    rest: &[u8],
    c: &Clock,
    zone: Option<(&str, i64)>,
    natural: bool,
    older: bool,
) -> Option<(Piece, usize)> {
    let k = |w: &[u8]| kw(rest, w, older);
    let num = |v: i64, width: usize, len: usize| Some((Piece::Num(v, width), len));
    let text = |s: String, len: usize| Some((Piece::Text(s), len));
    if k(b"Y,YYY") {
        return text(group_thousands(&alloc::format!("{}", c.disp_y)), 5);
    }
    for (word, v, width) in [
        (&b"YYYY"[..], c.disp_y, 4),
        (b"IYYY", c.iso_year, 4),
        (b"HH24", i64::from(c.hh24), 2),
        (b"HH12", i64::from(c.hh12), 2),
    ] {
        if k(word) {
            return num(v, width, 4);
        }
    }
    if k(b"IYY") {
        return text(alloc::format!("{:03}", c.iso_year.rem_euclid(1000)), 3);
    }
    if k(b"YYY") {
        return text(alloc::format!("{:03}", c.disp_y.rem_euclid(1000)), 3);
    }
    if k(b"DDD") {
        return num(c.day_of_year, 3, 3);
    }
    if let Some(found) = name_at(rest, c, natural) {
        return Some(found);
    }
    if k(b"YY") {
        return text(alloc::format!("{:02}", c.disp_y.rem_euclid(100)), 2);
    }
    if k(b"IW") {
        return num(c.iso_week, 2, 2);
    }
    if k(b"IY") {
        return text(alloc::format!("{:02}", c.iso_year.rem_euclid(100)), 2);
    }
    if k(b"IDDD") {
        // the day of the ISO week-year
        return text(alloc::format!("{:03}", (c.iso_week - 1) * 7 + c.iso_dow), 4);
    }
    if k(b"ID") {
        return text(alloc::format!("{}", c.iso_dow), 2);
    }
    for (word, v) in [
        (&b"MM"[..], i64::from(c.mo)),
        (b"DD", i64::from(c.d)),
        (b"MI", i64::from(c.mi)),
    ] {
        if k(word) {
            return num(v, 2, 2);
        }
    }
    let seconds = i64::from(c.hh24 * 3600 + c.mi * 60 + c.ss);
    if k(b"SSSSS") {
        return text(alloc::format!("{seconds}"), 5);
    }
    if k(b"SSSS") {
        return text(alloc::format!("{seconds}"), 4);
    }
    if let Some(found) = zone_at(rest, zone, older) {
        return Some(found);
    }
    clock_or_date_at(rest, c, older)
}

/// The clock, era and remaining date fields, after the zone ones.
fn clock_or_date_at(rest: &[u8], c: &Clock, older: bool) -> Option<(Piece, usize)> {
    let k = |w: &[u8]| kw(rest, w, older);
    let text = |s: String, len: usize| Some((Piece::Text(s), len));
    if k(b"FF") && rest.get(2).is_some_and(u8::is_ascii_digit) {
        // the first N digits of the fractional second
        let n = usize::from(rest[2] - b'0');
        return text(alloc::format!("{:06}", c.us)[..n.min(6)].into(), 3);
    }
    for (word, v) in [
        (&b"SS"[..], i64::from(c.ss)),
        (b"WW", c.week_of_year),
        (b"CC", c.century),
    ] {
        if k(word) {
            return Some((Piece::Num(v, 2), 2));
        }
    }
    if k(b"MS") {
        return text(alloc::format!("{:03}", c.ms), 2);
    }
    if k(b"US") {
        return text(alloc::format!("{:06}", c.us), 2);
    }
    if let Some((s, len)) = marker_at(rest, c) {
        return text(s.into(), len);
    }
    if k(b"HH") {
        return Some((Piece::Num(i64::from(c.hh12), 2), 2));
    }
    if k(b"Y") || k(b"I") {
        // the last digit of the year or the ISO year
        let base = if rest[0].eq_ignore_ascii_case(&b'I') {
            c.iso_year
        } else {
            c.disp_y
        };
        return text(alloc::format!("{}", base.rem_euclid(10)), 1);
    }
    if k(b"D") {
        return Some((Piece::Num(c.dow_sun1, 1), 1));
    }
    let single = [
        (&b"Q"[..], c.quarter),
        (b"W", c.week_of_month),
        (b"J", c.julian),
    ];
    let (_, v) = single.into_iter().find(|(w, _)| k(w))?;
    text(alloc::format!("{v}"), 1)
}

/// A month or weekday name, or a roman month, in the case its keyword is spelled in.
fn name_at(rest: &[u8], c: &Clock, natural: bool) -> Option<(Piece, usize)> {
    let pad = |width: usize| if natural { None } else { Some(width) };
    let month = (c.mo - 1) as usize;
    let names: [(&[u8], &str, Option<usize>); 6] = [
        (b"MONTH", MONTH_FULL[month], pad(9)),
        (b"MON", MONTH_ABBR[month], None),
        (b"DAY", DAY_FULL[c.dow_mon0], pad(9)),
        (b"DY", DAY_ABBR[c.dow_mon0], None),
        (b"RM", MONTH_ROMAN[month], pad(4)),
        (b"", "", None),
    ];
    for (word, name, width) in names.into_iter().take(5) {
        let Some(at) = rest.get(..word.len()) else {
            continue;
        };
        let upper = at == word;
        let lower = at
            .iter()
            .zip(word)
            .all(|(a, w)| *a == w.to_ascii_lowercase());
        // `Month`, `Mon`, `Day`, `Dy` write the name capitalized; a roman month has no such form
        let titled = word != b"RM"
            && at[0] == word[0]
            && at[1..]
                .iter()
                .zip(&word[1..])
                .all(|(a, w)| *a == w.to_ascii_lowercase());
        if upper || lower || titled {
            let s = cased_name(name, upper, lower && !upper, width);
            return Some((Piece::Text(s), word.len()));
        }
    }
    None
}

/// The zone fields: `TZH`, `TZM`, `TZ` / `tz`, `OF`.
fn zone_at(rest: &[u8], zone: Option<(&str, i64)>, older: bool) -> Option<(Piece, usize)> {
    let k = |w: &[u8]| kw(rest, w, older);
    let text = |s: String, len: usize| Some((Piece::Text(s), len));
    if k(b"TZH") {
        return text(zone_hours(zone), 3);
    }
    if k(b"TZM") {
        return text(zone_minutes(zone), 3);
    }
    if rest.starts_with(b"TZ") || rest.starts_with(b"tz") {
        let name = zone.map_or_else(|| String::from("UTC"), |(n, _)| String::from(n));
        let upper = rest.starts_with(b"TZ");
        return text(
            if upper {
                name.to_uppercase()
            } else {
                name.to_lowercase()
            },
            2,
        );
    }
    if k(b"OF") {
        // the minutes only when there are any (`+05:30`, `+09`)
        let mut s = zone_hours(zone);
        let minutes = zone_minutes(zone);
        if minutes != "00" {
            s.push(':');
            s.push_str(&minutes);
        }
        return text(s, 2);
    }
    None
}

/// A meridiem or era marker, spelled in its keyword's case and dots: the value's own half-day
/// or era, whichever of the pair the keyword names.
fn marker_at(rest: &[u8], c: &Clock) -> Option<(&'static str, usize)> {
    let pm = c.hh24 >= 12;
    let bc = c.bc();
    let pairs: [(&[u8], &[u8], &str, &str); 8] = [
        (b"A.M.", b"P.M.", "A.M.", "P.M."),
        (b"a.m.", b"p.m.", "a.m.", "p.m."),
        (b"B.C.", b"A.D.", "B.C.", "A.D."),
        (b"b.c.", b"a.d.", "b.c.", "a.d."),
        (b"AM", b"PM", "AM", "PM"),
        (b"am", b"pm", "am", "pm"),
        (b"BC", b"AD", "BC", "AD"),
        (b"bc", b"ad", "bc", "ad"),
    ];
    let (a, _, first, second) = pairs
        .into_iter()
        .find(|(a, b, ..)| rest.starts_with(a) || rest.starts_with(b))?;
    let era = a[0].eq_ignore_ascii_case(&b'B');
    let second_half = if era { !bc } else { pm };
    Some((if second_half { second } else { first }, a.len()))
}
