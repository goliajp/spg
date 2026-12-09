//! Datetime template parsing (`to_date`, `to_timestamp` and the jsonpath
//! `.datetime(template)` family, which uses PG's standard mode: separators
//! must match, the whole input must be consumed, and the fields present
//! decide the result type).

mod fields;
mod tokens;
mod words;

use alloc::string::String;
use alloc::vec::Vec;

use fields::{Raw, read_field, resolve};
pub(super) use tokens::{F, MONTHS, starts_with_ci};
use tokens::{is_digit_field, prefix_at, token_at};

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

pub(super) struct St<'a> {
    pub(super) inp: &'a [char],
    pub(super) fmt: &'a [char],
    pub(super) ii: usize,
    pub(super) std: bool,
    /// the field being read has a `FM` prefix: it reads every digit there is
    pub(super) fm: bool,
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
        // past a prefix to the token it modifies; a release before 9.2.0 read a prefix as text
        let prefix = prefix_at(self.fmt, after).is_some() && !crate::replay_mode::older_release();
        let after = after + 2 * usize::from(prefix);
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
            // `YYYY-MM-DD`), and one before digits exactly its width; a statement a release
            // before 9.2.0 logged read up to the width
            let older = crate::replay_mode::older_release();
            let greedy = (self.slurp(after) || self.fm) && !older;
            if !greedy && !older {
                return self.fixed_width(key, width);
            }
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
        if !(self.slurp(after) || self.fm) {
            return self.fixed_width(key, width);
        }
        let start = self.ii;
        let mut j = start;
        let mut neg = false;
        if matches!(self.inp.get(j), Some('+' | '-')) {
            neg = self.inp[j] == '-';
            j += 1;
        }
        let digits_start = j;
        let mut val: i64 = 0;
        while let Some(d) = self.inp.get(j).and_then(|c| c.to_digit(10)) {
            val = val.saturating_mul(10).saturating_add(i64::from(d));
            j += 1;
        }
        let used = j - digits_start;
        if used == 0 {
            return Err(not_an_integer(&self.rest(width), key));
        }
        if val > i64::from(i32::MAX) {
            return Err(int_out_of_range(key));
        }
        self.ii = j;
        Ok((if neg { -val } else { val }, used))
    }

    /// a field read at exactly its width, the next template item being digits: fewer characters
    /// left, or fewer of them read, is PG's refusal
    fn fixed_width(&mut self, key: &str, width: usize) -> Result<(i64, usize), TemplateError> {
        let start = self.ii;
        let remain = self.inp.len() - start;
        if remain < width {
            return Err(fmt_err(alloc::format!(
                "source string too short for \"{key}\" formatting field DETAIL: Field requires {width} characters, but only {remain} remain.\nHINT:  If your source string is not fixed-width, try using the \"FM\" modifier."
            )));
        }
        // read as C's strtol reads the field's characters: blanks and a sign may lead the digits
        let field = &self.inp[start..start + width];
        let blanks = (field.iter())
            .take_while(|c| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r'))
            .count();
        let neg = field.get(blanks) == Some(&'-');
        let signed = blanks + usize::from(matches!(field.get(blanks), Some('+' | '-')));
        let digits = (field[signed..].iter())
            .take_while(|c| c.is_ascii_digit())
            .count();
        if digits == 0 {
            return Err(not_an_integer(&self.rest(width), key));
        }
        let used = signed + digits;
        if used < width {
            return Err(fmt_err(alloc::format!(
                "invalid value \"{}\" for \"{key}\" DETAIL: Field requires {width} characters, but only {used} could be parsed.\nHINT:  If your source string is not fixed-width, try using the \"FM\" modifier.",
                self.rest(width)
            )));
        }
        let val = (field[signed..].iter())
            .fold(0i64, |v, c| v * 10 + i64::from(c.to_digit(10).unwrap_or(0)));
        self.ii = start + width;
        Ok((if neg { -val } else { val }, width))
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
        fm: false,
    };
    let older = crate::replay_mode::older_release();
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
        // the lenient reading stops where the input does: the fields left keep their defaults
        if st.ii >= in_chars.len() && !older {
            break;
        }
        // a prefix modifies the token right after it and is dropped when none follows, the next
        // text then read as text (`FMFMDD` is `F`, `M`, `DD`); a statement a release before
        // 9.2.0 logged read it as text
        let prefix = prefix_at(&fmt_chars, fi).filter(|_| !older);
        fi += if prefix.is_some() { 2 } else { 0 };
        if let Some((f, width, len)) = token_at(&fmt_chars, fi) {
            let key: String = fmt_chars[fi..fi + len].iter().collect();
            fi += len;
            st.fm = prefix == Some(true);
            read_field(&mut st, &mut raw, f, &key, width, fi)?;
            continue;
        }
        let Some(&c) = fmt_chars.get(fi) else {
            break;
        };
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
