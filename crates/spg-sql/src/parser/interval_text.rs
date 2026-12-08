//! The text of an interval literal read as `(months, days, micros)`.

impl super::Parser {
    /// An interval's text as this statement's release reads it.
    pub(super) fn interval_text(&self, s: &str) -> Option<(i32, i32, i64)> {
        self.interval_reader()(s)
    }

    pub(super) fn interval_reader(&self) -> fn(&str) -> Option<(i32, i32, i64)> {
        if self.older_release {
            parse_interval_text_before_920
        } else {
            parse_interval_text
        }
    }
}

use alloc::vec::Vec;

/// ISO 8601 duration input for INTERVAL: `P1Y2M3DT4H5M6S`. Before the `T`,
/// `M` is months; after it, `M` is minutes. Returns `(months, days, micros)`.
#[allow(clippy::cast_possible_truncation)]
fn parse_iso8601_interval(rest: &str) -> Option<(i32, i32, i64)> {
    let mut months: i64 = 0;
    let mut days: i64 = 0;
    let mut micros: i64 = 0;
    let mut in_time = false;
    let mut num = alloc::string::String::new();
    for ch in rest.chars() {
        if ch.is_ascii_digit() || ch == '.' || ch == '-' || ch == '+' {
            num.push(ch);
            continue;
        }
        if ch == 'T' || ch == 't' {
            if !num.is_empty() {
                return None;
            }
            in_time = true;
            continue;
        }
        let n: f64 = num.parse().ok()?;
        num.clear();
        match (ch, in_time) {
            ('Y' | 'y', false) => months += (n * 12.0) as i64,
            ('M', false) => months += n as i64,
            ('W' | 'w', false) => days += (n * 7.0) as i64,
            ('D' | 'd', false) => days += n as i64,
            ('H' | 'h', true) => micros += (n * 3_600_000_000.0) as i64,
            ('M', true) => micros += (n * 60_000_000.0) as i64,
            ('S' | 's', true) => micros += (n * 1_000_000.0) as i64,
            _ => return None,
        }
    }
    if !num.is_empty() {
        return None;
    }
    Some((
        i32::try_from(months).ok()?,
        i32::try_from(days).ok()?,
        micros,
    ))
}

/// PG year-month shorthand for INTERVAL: `1-2` = 1 year 2 mons (an optional
/// leading `-` negates the whole value). Rejects date-like strings.
fn parse_year_month_interval(s: &str) -> Option<(i32, i32, i64)> {
    let (neg, body) = match s.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, s),
    };
    let (y, m) = body.split_once('-')?;
    let years: i32 = y.parse().ok()?;
    let mons: i32 = m.parse().ok()?;
    if years < 0 || !(0..12).contains(&mons) {
        return None;
    }
    let total = years.checked_mul(12)?.checked_add(mons)?;
    Some((if neg { -total } else { total }, 0, 0))
}

/// Parse a clock-time interval token `HH:MM[:SS[.ffffff]]` (optionally signed)
/// into microseconds. Used for the `3 days 14:30:45` / bare `14:30:45` forms.
fn parse_interval_clock(tok: &str, round: bool) -> Option<i64> {
    let (neg, body) = match tok.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, tok.strip_prefix('+').unwrap_or(tok)),
    };
    let mut it = body.split(':');
    let h: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let s_tok = it.next().unwrap_or("0");
    if it.next().is_some() {
        return None;
    }
    let sec_us = decimal_seconds(s_tok, round)?;
    let total = h
        .checked_mul(3_600_000_000)?
        .checked_add(m.checked_mul(60_000_000)?)?
        .checked_add(sec_us)?;
    Some(if neg { -total } else { total })
}

/// Unsigned `S[.fff…]` seconds as microseconds. Digits past the sixth round as PostgreSQL 18.6
/// rounds them, the fraction read as a double and its microseconds rounded half to even
/// (`.1234567` is 123457, `.1234565` 123456, `.9999995` a whole second); `round` false cuts
/// them, as a release before 9.2.0 did.
fn decimal_seconds(text: &str, round: bool) -> Option<i64> {
    let (sec, frac) = text.split_once('.').unwrap_or((text, ""));
    if !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut us = sec.parse::<i64>().ok()?.checked_mul(1_000_000)?;
    if frac.len() > 6 && round {
        let x: f64 = alloc::format!("0.{frac}").parse::<f64>().ok()? * 1_000_000.0;
        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
        let (whole, rest) = (x as i64, x - (x as i64) as f64);
        let up = rest > 0.5 || rest == 0.5 && whole % 2 == 1;
        return us.checked_add(whole + i64::from(up));
    }
    let mut f = alloc::string::String::from(frac);
    while f.len() < 6 {
        f.push('0');
    }
    f.truncate(6);
    us = us.checked_add(f.parse::<i64>().ok()?)?;
    Some(us)
}

/// v7.39 (read01 round 77) — one canonical name per interval unit, covering
/// every spelling PG accepts (measured against live PG18.4, not guessed):
/// `min` / `mins` / `m` are minutes, `mon` / `mons` are months, `y` is years.
/// Before this, the unit table matched long names only, with an ad-hoc
/// `strip_suffix('s')` in front of it — so `'15 min'` (and `hrs`, `secs`,
/// `yrs`, every abbreviation anyone actually types) was "cannot parse as
/// INTERVAL", and it had also grown arms for the debris that stripping leaves
/// behind (`centurie`, `millenniu`). Two parallel unit matches (integer and
/// fractional) both read from this one table now.
fn canonical_interval_unit(raw: &str) -> Option<&'static str> {
    let u = raw.to_ascii_lowercase();
    Some(match u.as_str() {
        "microsecond" | "microseconds" | "us" | "usec" | "usecs" | "usecond" | "useconds" => {
            "microsecond"
        }
        "millisecond" | "milliseconds" | "ms" | "msec" | "msecs" | "msecond" | "mseconds" => {
            "millisecond"
        }
        "second" | "seconds" | "sec" | "secs" | "s" => "second",
        "minute" | "minutes" | "min" | "mins" | "m" => "minute",
        "hour" | "hours" | "hr" | "hrs" | "h" => "hour",
        "day" | "days" | "d" => "day",
        "week" | "weeks" | "w" => "week",
        "month" | "months" | "mon" | "mons" => "month",
        "year" | "years" | "yr" | "yrs" | "y" => "year",
        "decade" | "decades" | "dec" | "decs" => "decade",
        "century" | "centuries" | "cent" | "c" => "century",
        "millennium" | "millenniums" | "millennia" | "mil" | "mils" => "millennium",
        _ => return None,
    })
}

/// Parse the text inside `INTERVAL '...'` into `(months, micros)`. Accepts
/// one or more `<n> <unit>` pairs separated by whitespace. `<n>` may be
/// negative. Returns `None` if any pair fails to parse or no pair is found.
///
/// Recognised units (case-insensitive, optional trailing `s`):
/// `microsecond`, `millisecond`, `second`, `minute`, `hour`, `day`, `week`,
/// `month`, `year`. `week` widens to 7 days; `year` widens to 12 months.
/// v7.37.5 β — returns `(months, days, micros)`. `days` is preserved
/// as its own dimension so `INTERVAL '1 day'` ≠ `INTERVAL '24 hours'`
/// (PG-canonical: DST and month-boundary semantics depend on this).
/// `week` rolls into `days` (× 7). Sub-day units flow into `micros`.
pub fn parse_interval_text(s: &str) -> Option<(i32, i32, i64)> {
    read(s, true)
}

/// As a release before 9.2.0 read an interval: seconds' digits past the sixth cut, not rounded.
pub fn parse_interval_text_before_920(s: &str) -> Option<(i32, i32, i64)> {
    read(s, false)
}

fn read(s: &str, round: bool) -> Option<(i32, i32, i64)> {
    // v7.38.19 — the two infinities, as the three extreme fields PostgreSQL itself puts on the
    // wire for them (`7fffffffffffffff 7fffffff 7fffffff` in binary COPY). `inf` is not one
    // (invalid input syntax on 18.4, unlike `'inf'::float8`).
    {
        let word = s.trim();
        let word = word.strip_prefix('@').map_or(word, str::trim);
        let (neg, body) = match word.strip_prefix('-') {
            Some(rest) => (true, rest.trim_start()),
            None => (false, word.strip_prefix('+').map_or(word, str::trim_start)),
        };
        if body.eq_ignore_ascii_case("infinity") {
            return Some(if neg {
                (i32::MIN, i32::MIN, i64::MIN)
            } else {
                (i32::MAX, i32::MAX, i64::MAX)
            });
        }
    }
    // v7.39 (read01 timestamp.c) — PG's postgres_verbose forms: a leading
    // `@` is decorative; a trailing `ago` negates the whole interval.
    let mut trimmed = s.trim();
    trimmed = trimmed.strip_prefix('@').map_or(trimmed, str::trim);
    let mut negate = false;
    if let Some(rest) = trimmed
        .strip_suffix("ago")
        .filter(|r| r.ends_with(char::is_whitespace) || r.is_empty())
    {
        negate = true;
        trimmed = rest.trim();
    }
    let finish = |v: Option<(i32, i32, i64)>| -> Option<(i32, i32, i64)> {
        let (mo, d, us) = v?;
        if negate {
            Some((mo.checked_neg()?, d.checked_neg()?, us.checked_neg()?))
        } else {
            Some((mo, d, us))
        }
    };
    let s = trimmed;
    // ISO 8601 duration (`P1Y2M3DT4H`) and PG's year-month shorthand (`1-2`)
    // are single tokens, not the `<n> <unit>` pair form handled below.
    if let Some(rest) = trimmed.strip_prefix(['P', 'p']) {
        return finish(parse_iso8601_interval(rest));
    }
    if !trimmed.contains(char::is_whitespace) && trimmed.contains('-') {
        if let Some(iv) = parse_year_month_interval(trimmed) {
            return finish(Some(iv));
        }
    }
    // v7.39 (GUC knife 3, differential) — PG accepts a bare number as
    // SECONDS: `INTERVAL '0'` = 00:00:00, `INTERVAL '5'` = 00:00:05,
    // fractions kept to the microsecond (`'1.5'` = 00:00:01.5).
    if !trimmed.is_empty() && !trimmed.contains(char::is_whitespace) {
        if let Ok(n) = trimmed.parse::<i64>() {
            return finish(Some((0, 0, n.checked_mul(1_000_000)?)));
        }
        if let Some(us) = signed_seconds(trimmed, round) {
            return finish(Some((0, 0, us)));
        }
        if let Ok(f) = trimmed.parse::<f64>() {
            if f.is_finite() {
                #[allow(clippy::cast_possible_truncation)]
                return finish(Some((0, 0, (f * 1_000_000.0) as i64)));
            }
        }
    }
    // v7.39 (round 243) — PG accepts the number and unit run together
    // (`'15h 2m 12s'`); split each token at the digit→letter boundary so
    // the `<n> <unit>` pair loop below sees them as two.
    let raw_parts: Vec<&str> = s.split_whitespace().collect();
    let mut parts: Vec<&str> = Vec::with_capacity(raw_parts.len());
    for p in raw_parts {
        let boundary = p
            .char_indices()
            .find(|(i, c)| {
                *i > 0
                    && c.is_ascii_alphabetic()
                    && p[..*i]
                        .chars()
                        .all(|d| d.is_ascii_digit() || matches!(d, '.' | '-' | '+'))
                    && p[..*i].chars().any(|d| d.is_ascii_digit())
            })
            .map(|(i, _)| i);
        match boundary {
            Some(i) => {
                parts.push(&p[..i]);
                parts.push(&p[i..]);
            }
            None => parts.push(p),
        }
    }
    // A bare clock-time token `HH:MM[:SS[.ffffff]]` carries the time-of-day
    // part (PG: `3 days 14:30:45`, or `14:30:45` alone). Extract it; whatever
    // remains is the `<n> <unit>` pair form handled below.
    let mut clock_us: i64 = 0;
    let mut had_clock = false;
    if let Some(pos) = parts.iter().position(|p| p.contains(':')) {
        clock_us = parse_interval_clock(parts[pos], round)?;
        parts.remove(pos);
        had_clock = true;
    }
    // v7.39 (read01 timestamp.c) — a lone bare number alongside a clock
    // time is DAYS (PG: '3 4:05:06' = 3 days 04:05:06).
    let mut lone_days: i32 = 0;
    if had_clock && parts.len() == 1 {
        if let Ok(n) = parts[0].parse::<i64>() {
            lone_days = i32::try_from(n).ok()?;
            parts.clear();
        }
    }
    if !parts.len().is_multiple_of(2) || (parts.is_empty() && !had_clock && lone_days == 0) {
        return None;
    }
    let mut months: i32 = 0;
    let mut days: i32 = lone_days;
    let mut micros: i64 = clock_us;
    let mut i = 0;
    while i < parts.len() {
        let unit_stripped = canonical_interval_unit(parts[i + 1])?;
        if let Ok(n) = parts[i].parse::<i64>() {
            match unit_stripped {
                "microsecond" => micros = micros.checked_add(n)?,
                "millisecond" => micros = micros.checked_add(n.checked_mul(1_000)?)?,
                "second" => micros = micros.checked_add(n.checked_mul(1_000_000)?)?,
                "minute" => micros = micros.checked_add(n.checked_mul(60_000_000)?)?,
                "hour" => micros = micros.checked_add(n.checked_mul(3_600_000_000)?)?,
                "day" => {
                    let n32 = i32::try_from(n).ok()?;
                    days = days.checked_add(n32)?;
                }
                "week" => {
                    let n32 = i32::try_from(n).ok()?;
                    days = days.checked_add(n32.checked_mul(7)?)?;
                }
                "month" => {
                    let n32 = i32::try_from(n).ok()?;
                    months = months.checked_add(n32)?;
                }
                "year" => {
                    let n32 = i32::try_from(n).ok()?;
                    months = months.checked_add(n32.checked_mul(12)?)?;
                }
                // v7.39 (read01 timestamp.c) — the larger calendar units.
                "decade" => {
                    let n32 = i32::try_from(n).ok()?;
                    months = months.checked_add(n32.checked_mul(120)?)?;
                }
                "century" => {
                    let n32 = i32::try_from(n).ok()?;
                    months = months.checked_add(n32.checked_mul(1200)?)?;
                }
                "millennium" => {
                    let n32 = i32::try_from(n).ok()?;
                    months = months.checked_add(n32.checked_mul(12000)?)?;
                }
                _ => return None,
            }
        } else if let Ok(f) = parts[i].parse::<f64>() {
            // Fractional units cascade down to the next-finer field the way
            // PG does: `1.5 days` -> `1 day 12:00:00`, `1.5 months` ->
            // `1 mon 15 days` (30-day month), `1.5 years` -> `1 year 6 mons`.
            // no_std: f64 has no trunc/fract/round methods, so do them with
            // casts (toward-zero) + explicit round-half-away-from-zero.
            #[allow(clippy::cast_possible_truncation)]
            fn round_i64(x: f64) -> i64 {
                if x >= 0.0 {
                    (x + 0.5) as i64
                } else {
                    (x - 0.5) as i64
                }
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
            fn add_days_frac(days: &mut i32, micros: &mut i64, d: f64) -> Option<()> {
                const DAY_US: f64 = 86_400_000_000.0;
                let whole = d as i64; // truncates toward zero
                let frac = d - whole as f64;
                *days = days.checked_add(i32::try_from(whole).ok()?)?;
                *micros = micros.checked_add(round_i64(frac * DAY_US))?;
                Some(())
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
            match unit_stripped {
                "microsecond" => micros = micros.checked_add(round_i64(f))?,
                "millisecond" => micros = micros.checked_add(round_i64(f * 1_000.0))?,
                "second" => {
                    let us = signed_seconds(parts[i], round).unwrap_or(round_i64(f * 1e6));
                    micros = micros.checked_add(us)?;
                }
                "minute" => micros = micros.checked_add(round_i64(f * 60_000_000.0))?,
                "hour" => micros = micros.checked_add(round_i64(f * 3_600_000_000.0))?,
                "day" => add_days_frac(&mut days, &mut micros, f)?,
                "week" => add_days_frac(&mut days, &mut micros, f * 7.0)?,
                "month" => {
                    let whole = f as i64;
                    months = months.checked_add(i32::try_from(whole).ok()?)?;
                    add_days_frac(&mut days, &mut micros, (f - whole as f64) * 30.0)?;
                }
                "year" => {
                    let m = f * 12.0;
                    let whole = m as i64;
                    months = months.checked_add(i32::try_from(whole).ok()?)?;
                    add_days_frac(&mut days, &mut micros, (m - whole as f64) * 30.0)?;
                }
                _ => return None,
            }
        } else {
            return None;
        }
        i += 2;
    }
    finish(Some((months, days, micros)))
}

/// `[+-]S.fff…` seconds, written as a number of seconds rather than on a clock, as
/// microseconds. With more than six fractional digits PostgreSQL 18.6 reads the fraction alone
/// as a double and rounds only what its microseconds leave over, an exact half toward zero:
/// `0.0000015` is 1 µs and `1.1234565` keeps `.123456`, where the clock rounds `.1234575` up to
/// `.123458`. None leaves the number to the reader before 9.2.0.
fn signed_seconds(text: &str, round: bool) -> Option<i64> {
    let digits = text.trim_start_matches(['-', '+']);
    let (whole, frac) = digits.split_once('.')?;
    if !round
        || frac.len() <= 6
        || text.len() - digits.len() > 1
        || !(whole.bytes().chain(frac.bytes())).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let secs: i64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let below = alloc::format!("0.{frac}").parse::<f64>().ok()? * 1_000_000.0;
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    let us = {
        let us = below as i64;
        us + i64::from(below - us as f64 > 0.5)
    };
    let total = secs.checked_mul(1_000_000)?.checked_add(us)?;
    Some(if text.starts_with('-') { -total } else { total })
}
