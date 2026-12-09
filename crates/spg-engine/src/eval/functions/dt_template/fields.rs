//! Reading one template field from the input, and turning the fields
//! read into a validated date / time / zone.

use alloc::string::String;

use super::{F, MONTHS, Parsed, St, TemplateError, fmt_err, starts_with_ci};

/// PG `adjust_partial_year_to_2020` (formatting.c): map a partial
/// (< 4-digit) year field toward the 1970-2069 window. Two-digit years
/// pivot at 70 ('70' → 1970, '69' → 2069); three-digit years fold via
/// the same downstream ranges ('970' → 1970).
fn adjust_partial_year_to_2020(year: i32) -> i32 {
    if year < 70 {
        year + 2000
    } else if year < 100 {
        year + 1900
    } else if year < 520 {
        year + 2000
    } else if year < 1000 {
        year + 1000
    } else {
        year
    }
}

/// Fields read from the input, resolved after the whole template.
#[derive(Default)]
pub(super) struct Raw {
    year_token: Option<(i32, u8)>,
    century: Option<i32>,
    month: Option<u32>,
    day: Option<u32>,
    hour: u32,
    minute: u32,
    second: u32,
    micros: u32,
    pm: Option<bool>,
    bc: bool,
    hh12: bool,
    doy: Option<u32>,
    iso_week: Option<u32>,
    iso_day: Option<u32>,
    julian: Option<i64>,
    tz_sign: i32,
    tzh: i64,
    tzm: i64,
    zoned: bool,
    zone_abbrev: bool,
    dated: bool,
    timed: bool,
}

pub(super) fn read_field(
    st: &mut St<'_>,
    raw: &mut Raw,
    f: F,
    key: &str,
    width: u8,
    after: usize,
) -> Result<(), TemplateError> {
    let mut int = |st: &mut St<'_>| st.int_field(key, width, after).map(|(v, _)| v);
    match f {
        F::Iyyy => raw.year_token = Some((int(st)? as i32, 4)),
        F::Yyyy => raw.year_token = Some((int(st)? as i32, 4)),
        F::Yyy => raw.year_token = Some((int(st)? as i32, 3)),
        F::Yy => raw.year_token = Some((int(st)? as i32, 2)),
        F::Iw => raw.iso_week = Some(int(st)? as u32),
        F::Id => raw.iso_day = Some(int(st)? as u32),
        F::J => raw.julian = Some(int(st)?),
        F::Cc => raw.century = Some(int(st)? as i32),
        F::Mm => raw.month = Some(int(st)? as u32),
        F::Ddd => raw.doy = Some(int(st)? as u32),
        F::Ww => raw.doy = Some((int(st)? as u32).saturating_sub(1) * 7 + 1),
        F::Dd => raw.day = Some(int(st)? as u32),
        F::Hh24 => raw.hour = int(st)? as u32,
        F::Hh12 | F::Hh => {
            raw.hour = int(st)? as u32;
            raw.hh12 = true;
        }
        F::Mi => raw.minute = int(st)? as u32,
        F::Sssss | F::Ssss => {
            let v = int(st)? as u32;
            raw.hour = v / 3600;
            raw.minute = (v / 60) % 60;
            raw.second = v % 60;
        }
        F::Ss => raw.second = int(st)? as u32,
        F::Us | F::Ff(_) | F::Ms => {
            let (v, used) = st.int_field(key, width, after)?;
            let unit = if f == F::Ms { 3 } else { 6 };
            raw.micros = if used > unit {
                u32::MAX
            } else {
                let scaled = v * 10i64.pow((unit - used) as u32);
                (if f == F::Ms { scaled * 1000 } else { scaled }) as u32
            };
        }
        F::Rm | F::Month | F::Mon => raw.month = Some(month_name(st, f)?),
        F::AmDots | F::Am => {
            let n = if f == F::AmDots { 4 } else { 2 };
            raw.pm = Some(starts_with_ci(
                st.inp,
                st.ii,
                if n == 4 { "P.M." } else { "PM" },
            ));
            st.ii += n;
        }
        F::Era(n) => {
            raw.bc = starts_with_ci(st.inp, st.ii, if n == 4 { "B.C." } else { "BC" });
            st.ii += usize::from(n);
        }
        F::Tzh => {
            st.skip_blanks();
            raw.tz_sign = match st.inp.get(st.ii) {
                Some('-') => -1,
                _ => 1,
            };
            if matches!(st.inp.get(st.ii), Some('+' | '-' | ' ')) {
                st.ii += 1;
            }
            raw.tzh = int(st)?;
            raw.zoned = true;
        }
        F::Tzm => {
            if raw.tz_sign == 0 {
                raw.tz_sign = 1;
            }
            raw.tzm = int(st)?;
            raw.zoned = true;
        }
        F::Tz | F::Of => zone_field(st, raw, f, key)?,
    }
    raw.dated |= matches!(
        f,
        F::Iyyy
            | F::Iw
            | F::Id
            | F::Rm
            | F::J
            | F::Yyyy
            | F::Yyy
            | F::Yy
            | F::Cc
            | F::Month
            | F::Mon
            | F::Mm
            | F::Ddd
            | F::Ww
            | F::Dd
    );
    raw.timed |= matches!(
        f,
        F::Hh24
            | F::Hh12
            | F::Hh
            | F::Mi
            | F::Sssss
            | F::Ssss
            | F::Ss
            | F::Us
            | F::Ms
            | F::Ff(_)
            | F::AmDots
            | F::Am
    );
    Ok(())
}

fn month_name(st: &mut St<'_>, f: F) -> Result<u32, TemplateError> {
    let ii = st.ii;
    if f == F::Rm {
        const RM: [&str; 12] = [
            "XII", "XI", "X", "IX", "VIII", "VII", "VI", "V", "IV", "III", "II", "I",
        ];
        let m = RM
            .iter()
            .position(|r| starts_with_ci(st.inp, ii, r))
            .ok_or_else(|| fmt_err(alloc::format!("unrecognized roman month at position {ii}")))?;
        st.ii += RM[m].len();
        return Ok(12 - m as u32);
    }
    let full = f == F::Month;
    let rest: String = st.inp[ii..].iter().collect::<String>().to_ascii_uppercase();
    let m = MONTHS
        .iter()
        .position(|name| {
            if full {
                rest.starts_with(name)
            } else {
                rest.len() >= 3
                    && name.starts_with(
                        &rest[..rest.char_indices().nth(3).map_or(rest.len(), |(i, _)| i)],
                    )
            }
        })
        .ok_or_else(|| {
            let what = if full { "month name" } else { "month abbrev" };
            fmt_err(alloc::format!("unrecognized {what} at position {ii}"))
        })?;
    st.ii += if full { MONTHS[m].len() } else { 3 };
    Ok(m as u32 + 1)
}

/// `TZ` (an abbreviation or an offset) and `OF` (an offset)
fn zone_field(st: &mut St<'_>, raw: &mut Raw, f: F, key: &str) -> Result<(), TemplateError> {
    st.skip_blanks();
    raw.zoned = true;
    if f == F::Tz && st.inp.get(st.ii).is_some_and(|c| c.is_alphabetic()) {
        for abbrev in ["UTC", "GMT", "Z"] {
            if starts_with_ci(st.inp, st.ii, abbrev) {
                st.ii += abbrev.len();
                raw.zone_abbrev = true;
                raw.tz_sign = 1;
                return Ok(());
            }
        }
        return Err(fmt_err(alloc::format!(
            "invalid value \"{}\" for \"{key}\" DETAIL: Time zone abbreviation is not recognized.",
            st.rest(usize::MAX)
        )));
    }
    raw.tz_sign = if st.inp.get(st.ii) == Some(&'-') {
        -1
    } else {
        1
    };
    if matches!(st.inp.get(st.ii), Some('+' | '-' | ' ')) {
        st.ii += 1;
    }
    let after = st.fmt.len();
    raw.tzh = st.int_field(key, 2, after)?.0;
    if st.inp.get(st.ii) == Some(&':') {
        st.ii += 1;
        raw.tzm = st.int_field(key, 2, after)?.0;
    }
    Ok(())
}

pub(super) fn resolve(raw: &Raw, input: &str, std: bool) -> Result<Parsed, TemplateError> {
    // PG's ZERO_tm leaves the year at 0 (astronomical), which is 1 BC —
    // a format with no year field yields 0001-01-01 ... BC.
    let mut year: i32 = 0;
    match (raw.century, raw.year_token) {
        (Some(cc), Some((yy, digits))) if digits <= 2 => year = (cc - 1) * 100 + yy,
        (Some(cc), _) => year = (cc - 1) * 100 + 1,
        (None, Some((v, digits))) => {
            year = if digits >= 4 {
                v
            } else {
                adjust_partial_year_to_2020(v)
            };
        }
        (None, None) => {}
    }
    // a BC year counts back from 1 BC, the astronomical year 0
    if raw.bc && year > 0 {
        year = 1 - year;
    }
    let mut month = raw.month.unwrap_or(1);
    let mut day = raw.day.unwrap_or(1);
    let out_of_range = || TemplateError {
        code: "22008",
        msg: alloc::format!("date/time field value out of range: \"{input}\""),
    };
    let other = |m: String| TemplateError {
        code: "22008",
        msg: m,
    };
    if let Some(j) = raw.julian {
        let abs =
            i32::try_from(j - 2_440_588).map_err(|_| other("Julian day out of range".into()))?;
        (year, month, day) = crate::eval::civil_from_days(abs);
    }
    if let Some(w) = raw.iso_week
        && raw.julian.is_none()
    {
        if !(1..=53).contains(&w) {
            return Err(other(alloc::format!("ISO week {w} out of range")));
        }
        let jan4 = crate::eval::days_from_civil(year, 1, 4);
        let jan4_dow_mon0 = (i64::from(jan4) + 3).rem_euclid(7) as i32;
        let d = raw.iso_day.unwrap_or(1);
        if !(1..=7).contains(&d) {
            return Err(other(alloc::format!("ISO day {d} out of range")));
        }
        let abs = jan4 - jan4_dow_mon0 + ((w - 1) * 7 + (d - 1)) as i32;
        (year, month, day) = crate::eval::civil_from_days(abs);
    }
    if let Some(d) = raw.doy {
        if !(1..=366).contains(&d) {
            return Err(other(alloc::format!("day-of-year {d} out of range")));
        }
        let abs = crate::eval::days_from_civil(year, 1, 1) + (d as i32) - 1;
        (_, month, day) = crate::eval::civil_from_days(abs);
    }
    let mut hour = raw.hour;
    if raw.hh12 {
        if std && !(1..=12).contains(&hour) {
            return Err(TemplateError {
                code: "22008",
                msg: alloc::format!(
                    "hour \"{hour}\" is invalid for the 12-hour clock\nHINT:  Use the 24-hour clock, or give an hour between 1 and 12."
                ),
            });
        }
        match raw.pm {
            Some(true) if hour < 12 => hour += 12,
            Some(false) | None if hour == 12 => hour = 0,
            _ => {}
        }
    }
    if !(1..=12).contains(&month) {
        return Err(out_of_range());
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_len: u32 = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    let second_cap = if std { 59 } else { 60 };
    if !(1..=month_len).contains(&day)
        || hour > 23
        || raw.minute > 59
        || raw.second > second_cap
        || raw.micros > 999_999
    {
        return Err(out_of_range());
    }
    let tz = if raw.zoned {
        if raw.tzh.abs() > 15 || !(0..=59).contains(&raw.tzm) {
            return Err(out_of_range());
        }
        Some(raw.tz_sign * (raw.tzh.unsigned_abs() as i32 * 3600 + raw.tzm as i32 * 60))
    } else {
        None
    };
    Ok(Parsed {
        year,
        month,
        day,
        hour,
        minute: raw.minute,
        second: raw.second,
        micros: raw.micros,
        dated: raw.dated,
        timed: raw.timed,
        tz,
    })
}
