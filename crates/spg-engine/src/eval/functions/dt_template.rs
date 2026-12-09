//! Datetime template parsing (`to_date`, `to_timestamp` and the jsonpath
//! `.datetime(template)` family, which uses PG's standard mode: separators
//! must match, the whole input must be consumed, and the fields present
//! decide the result type).

mod fields;

use alloc::string::String;
use alloc::vec::Vec;

use fields::{Raw, read_field, resolve};

#[derive(Debug, Clone, Default)]
pub(crate) struct Parsed {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub micros: u32,
    pub dated: bool,
    pub timed: bool,
    /// offset in seconds east of UTC when a zone field was present
    pub tz: Option<i32>,
}

/// SQLSTATE and PG's message (DETAIL / HINT appended in the engine's form)
#[derive(Debug, Clone)]
pub(crate) struct TemplateError {
    pub code: &'static str,
    pub msg: String,
}

pub(super) fn fmt_err(msg: String) -> TemplateError {
    TemplateError { code: "22007", msg }
}

/// `to_date` / `to_timestamp`: the classic, lenient reading
pub(super) fn parse_by_format(
    input: &str,
    fmt: &str,
) -> Result<(i32, u32, u32, u32, u32, u32, u32), String> {
    let p = parse_template(input, fmt, false).map_err(|e| e.msg)?;
    Ok((p.year, p.month, p.day, p.hour, p.minute, p.second, p.micros))
}

/// `to_date`: the day the template reads, PG's `date out of range` naming the input when it lies
/// outside 4714-11-24 BC .. 5874897-12-31 (matches PG18 behavior); a statement a release before
/// 9.2.0 logged took any day.
pub(super) fn to_date(input: &str, fmt: &str) -> Result<i32, crate::eval::EvalError> {
    let (y, m, d, ..) =
        parse_by_format(input, fmt).map_err(|e| crate::eval::EvalError::TypeMismatch {
            detail: alloc::format!("{e}"),
        })?;
    let in_range = ((-4713, 11, 24)..=(5_874_897, 12, 31)).contains(&(y, m, d));
    if !in_range && !crate::replay_mode::older_release() {
        return Err(crate::eval::zone_wall::out_of_range(alloc::format!(
            "date out of range: \"{input}\""
        )));
    }
    Ok(crate::eval::days_from_civil(y, m, d))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum F {
    Iyyy,
    Iw,
    Id,
    Rm,
    J,
    Yyyy,
    Yyy,
    Yy,
    Cc,
    Month,
    Mon,
    Mm,
    Ddd,
    Ww,
    Dd,
    Hh24,
    Hh12,
    Hh,
    Mi,
    Sssss,
    Ssss,
    Ss,
    Us,
    Ms,
    Ff(u8),
    AmDots,
    Am,
    /// `BC` / `AD` and their dotted spellings, whose width is the text's
    Era(u8),
    Tzh,
    Tzm,
    Tz,
    Of,
}

// longest first, so a shorter token never shadows a longer one
const TOKENS: &[(&str, F, u8)] = &[
    ("IYYY", F::Iyyy, 4),
    ("IW", F::Iw, 2),
    ("ID", F::Id, 1),
    ("RM", F::Rm, 0),
    ("J", F::J, 7),
    ("YYYY", F::Yyyy, 4),
    ("YYY", F::Yyy, 3),
    ("YY", F::Yy, 2),
    ("CC", F::Cc, 2),
    ("MONTH", F::Month, 0),
    ("MON", F::Mon, 0),
    ("MM", F::Mm, 2),
    ("DDD", F::Ddd, 3),
    ("WW", F::Ww, 2),
    ("DD", F::Dd, 2),
    ("HH24", F::Hh24, 2),
    ("HH12", F::Hh12, 2),
    ("HH", F::Hh, 2),
    ("MI", F::Mi, 2),
    ("SSSSS", F::Sssss, 5),
    ("SSSS", F::Ssss, 5),
    ("SS", F::Ss, 2),
    ("US", F::Us, 6),
    ("MS", F::Ms, 3),
    ("FF1", F::Ff(1), 1),
    ("FF2", F::Ff(2), 2),
    ("FF3", F::Ff(3), 3),
    ("FF4", F::Ff(4), 4),
    ("FF5", F::Ff(5), 5),
    ("FF6", F::Ff(6), 6),
    ("B.C.", F::Era(4), 0),
    ("A.D.", F::Era(4), 0),
    ("BC", F::Era(2), 0),
    ("AD", F::Era(2), 0),
    ("A.M.", F::AmDots, 0),
    ("P.M.", F::AmDots, 0),
    ("AM", F::Am, 0),
    ("PM", F::Am, 0),
    ("TZH", F::Tzh, 2),
    ("TZM", F::Tzm, 2),
    ("TZ", F::Tz, 0),
    ("OF", F::Of, 0),
];

pub(super) const MONTHS: [&str; 12] = [
    "JANUARY",
    "FEBRUARY",
    "MARCH",
    "APRIL",
    "MAY",
    "JUNE",
    "JULY",
    "AUGUST",
    "SEPTEMBER",
    "OCTOBER",
    "NOVEMBER",
    "DECEMBER",
];

pub(super) fn starts_with_ci(hay: &[char], pos: usize, needle: &str) -> bool {
    needle
        .chars()
        .enumerate()
        .all(|(k, c)| hay.get(pos + k).is_some_and(|h| h.eq_ignore_ascii_case(&c)))
}

fn token_at(fmt: &[char], fi: usize) -> Option<(F, u8, usize)> {
    // a statement a release before 9.2.0 logged read an era as plain text
    let older = crate::replay_mode::older_release();
    TOKENS
        .iter()
        .filter(|(_, f, _)| !(older && matches!(f, F::Era(_))))
        .find(|(name, ..)| starts_with_ci(fmt, fi, name))
        .map(|(name, f, w)| (*f, *w, name.len()))
}

fn is_digit_field(f: F) -> bool {
    !matches!(
        f,
        F::Rm | F::Month | F::Mon | F::AmDots | F::Am | F::Era(_) | F::Tz | F::Of
    )
}

pub(super) struct St<'a> {
    pub(super) inp: &'a [char],
    pub(super) fmt: &'a [char],
    pub(super) ii: usize,
    pub(super) std: bool,
}

impl St<'_> {
    pub(super) fn skip_blanks(&mut self) {
        while self.ii < self.inp.len() && self.inp[self.ii].is_whitespace() {
            self.ii += 1;
        }
    }

    pub(super) fn rest(&self, max: usize) -> String {
        self.inp[self.ii..].iter().take(max).collect()
    }

    /// PG reads a field greedily unless the next template item is digits
    fn slurp(&self, after: usize) -> bool {
        match token_at(self.fmt, after) {
            _ if after >= self.fmt.len() => true,
            Some((f, ..)) => !is_digit_field(f),
            None => !self.fmt[after].is_ascii_digit(),
        }
    }

    /// an integer field; `key` is the template text, `after` the template
    /// position following it; returns the value and the digits consumed
    pub(super) fn int_field(
        &mut self,
        key: &str,
        width: u8,
        after: usize,
    ) -> Result<(i64, usize), TemplateError> {
        self.skip_blanks();
        let width = usize::from(width);
        if !self.std {
            // a field before a separator reads every digit, as PG's does (`294247-01-10` with
            // `YYYY-MM-DD`); a statement a release before 9.2.0 logged read the width
            let greedy = self.slurp(after) && !crate::replay_mode::older_release();
            let limit = if greedy { usize::MAX } else { width };
            let start = self.ii;
            let mut val: i64 = 0;
            while self.ii < self.inp.len() && self.ii - start < limit {
                let Some(d) = self.inp[self.ii].to_digit(10) else {
                    break;
                };
                val = val.saturating_mul(10).saturating_add(i64::from(d));
                self.ii += 1;
            }
            if self.ii == start {
                return Err(not_an_integer(&self.rest(width), key));
            }
            if greedy && val > i64::from(i32::MAX) {
                return Err(int_out_of_range(key));
            }
            return Ok((val, self.ii - start));
        }
        let start = self.ii;
        let greedy = self.slurp(after);
        if !greedy && self.inp.len() - start < width {
            let remain = self.inp.len() - start;
            return Err(fmt_err(alloc::format!(
                "source string too short for \"{key}\" formatting field DETAIL: Field requires {width} characters, but only {remain} remain.\nHINT:  If your source string is not fixed-width, try using the \"FM\" modifier."
            )));
        }
        let mut j = start;
        let mut neg = false;
        if greedy && matches!(self.inp.get(j), Some('+' | '-')) {
            neg = self.inp[j] == '-';
            j += 1;
        }
        let digits_start = j;
        let limit = if greedy { usize::MAX } else { start + width };
        let mut val: i64 = 0;
        while j < self.inp.len() && j < limit {
            let Some(d) = self.inp[j].to_digit(10) else {
                break;
            };
            val = val.saturating_mul(10).saturating_add(i64::from(d));
            j += 1;
        }
        let used = j - digits_start;
        if used == 0 {
            return Err(not_an_integer(&self.rest(width), key));
        }
        if !greedy && used < width {
            return Err(fmt_err(alloc::format!(
                "invalid value \"{}\" for \"{key}\" DETAIL: Field requires {width} characters, but only {used} could be parsed.\nHINT:  If your source string is not fixed-width, try using the \"FM\" modifier.",
                self.rest(width)
            )));
        }
        if val > i64::from(i32::MAX) {
            return Err(int_out_of_range(key));
        }
        self.ii = j;
        Ok((if neg { -val } else { val }, used))
    }
}

fn int_out_of_range(key: &str) -> TemplateError {
    fmt_err(alloc::format!(
        "value for \"{key}\" in source string is out of range DETAIL: Value must be in the range -2147483648 to 2147483647."
    ))
}

/// PG's words for a numeric field with no digits: the next input
/// characters the field would take, and the format token as written
fn not_an_integer(chunk: &str, key: &str) -> TemplateError {
    fmt_err(alloc::format!(
        "invalid value \"{chunk}\" for \"{key}\" DETAIL: Value must be an integer."
    ))
}

pub(crate) fn parse_template(input: &str, fmt: &str, std: bool) -> Result<Parsed, TemplateError> {
    let fmt_chars: Vec<char> = fmt.chars().collect();
    let in_chars: Vec<char> = input.chars().collect();
    let mut st = St {
        inp: &in_chars,
        fmt: &fmt_chars,
        ii: 0,
        std,
    };
    let mut raw = Raw::default();
    let mut fi = 0usize;
    if std {
        st.skip_blanks();
    }
    while fi < fmt_chars.len() {
        if std && st.ii >= in_chars.len() {
            return Err(fmt_err(
                "input string is too short for datetime format".into(),
            ));
        }
        if let Some((f, width, len)) = token_at(&fmt_chars, fi) {
            let key: String = fmt_chars[fi..fi + len].iter().collect();
            fi += len;
            read_field(&mut st, &mut raw, f, &key, width, fi)?;
            continue;
        }
        let c = fmt_chars[fi];
        fi += 1;
        if c == '"' {
            while fi < fmt_chars.len() && fmt_chars[fi] != '"' {
                fi += 1;
                if st.ii < in_chars.len() {
                    st.ii += 1;
                }
            }
            fi += 1;
            continue;
        }
        let separator = c == ' ' || (c.is_ascii_graphic() && !c.is_ascii_alphanumeric());
        if std && separator {
            if in_chars.get(st.ii) != Some(&c) {
                return Err(fmt_err(alloc::format!(
                    "unmatched format separator \"{c}\""
                )));
            }
            st.ii += 1;
        } else if !std && c.is_whitespace() {
            st.skip_blanks();
        } else if st.ii < in_chars.len() {
            st.ii += 1;
        }
    }
    if std {
        st.skip_blanks();
        if st.ii < in_chars.len() {
            return Err(fmt_err(
                "trailing characters remain in input string after datetime format".into(),
            ));
        }
    }
    resolve(&raw, input, std)
}
