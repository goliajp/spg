//! Numbers as libxml reads and writes them in XPath. Reading folds the
//! digits one at a time (so a long literal can land an ulp away from the
//! nearest double, which PostgreSQL then prints); writing keeps 15
//! significant digits.

use alloc::string::String;

/// The number at the head of `s` (`digits[.digits][e[±]digits]`) and how
/// many bytes it took.
pub(super) fn parse_digits(s: &str) -> (f64, usize) {
    let b = s.as_bytes();
    let mut i = 0;
    let mut whole = 0.0_f64;
    while i < b.len() && b[i].is_ascii_digit() {
        whole = whole * 10.0 + f64::from(b[i] - b'0');
        i += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let mut frac = 0.0_f64;
        let mut places = 0_i32;
        while i < b.len() && b[i].is_ascii_digit() {
            frac = frac * 10.0 + f64::from(b[i] - b'0');
            places += 1;
            i += 1;
        }
        whole += frac / 10f64.powi(places);
    }
    if i < b.len() && matches!(b[i], b'e' | b'E') {
        let mut j = i + 1;
        let negative = j < b.len() && b[j] == b'-';
        if j < b.len() && matches!(b[j], b'+' | b'-') {
            j += 1;
        }
        if j < b.len() && b[j].is_ascii_digit() {
            let mut exp = 0_i32;
            while j < b.len() && b[j].is_ascii_digit() {
                exp = exp
                    .saturating_mul(10)
                    .saturating_add(i32::from(b[j] - b'0'));
                j += 1;
            }
            whole *= 10f64.powf(f64::from(if negative { -exp } else { exp }));
            i = j;
        } else if j == i + 1 {
            i = j;
        }
    }
    (whole, i)
}

const BLANK: [char; 4] = [' ', '\t', '\n', '\r'];

/// XPath's `number(string)`: surrounding white space, an optional minus,
/// the digits; anything else is NaN.
pub(super) fn parse_number(s: &str) -> f64 {
    let t = s.trim_start_matches(BLANK);
    if t.is_empty() {
        return f64::NAN;
    }
    let (negative, body) = match t.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, t),
    };
    if body.starts_with('.') && !body[1..].starts_with(|c: char| c.is_ascii_digit()) {
        return f64::NAN;
    }
    let (v, used) = parse_digits(body);
    if !body[used..].trim_start_matches(BLANK).is_empty() {
        return f64::NAN;
    }
    if negative { -v } else { v }
}

/// XPath's `string(number)`: integers in an int's range as they are, and
/// otherwise 15 significant digits, in exponent form past 1e9 or under
/// 1e-5, trailing zeros dropped.
pub(super) fn format(v: f64) -> String {
    if v.is_nan() {
        return String::from("NaN");
    }
    if v.is_infinite() {
        return String::from(if v > 0.0 { "Infinity" } else { "-Infinity" });
    }
    if v == 0.0 {
        return String::from("0");
    }
    if v > f64::from(i32::MIN) && v < f64::from(i32::MAX) && v.fract() == 0.0 {
        return alloc::format!("{v:.0}");
    }
    let abs = v.abs();
    if !(1e-5..=1e9).contains(&abs) {
        let sci = alloc::format!("{v:.14e}");
        let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
        let exp: i32 = exp.parse().unwrap_or(0);
        let sign = if exp < 0 { '-' } else { '+' };
        return alloc::format!("{}e{sign}{:02}", trim_zeros(mantissa), exp.abs());
    }
    let int_place = abs.log10() as i32;
    let places = if int_place > 0 {
        14 - int_place
    } else {
        15 - int_place
    };
    let fixed = alloc::format!("{v:.*}", usize::try_from(places.max(0)).unwrap_or(0));
    String::from(trim_zeros(&fixed))
}

fn trim_zeros(s: &str) -> &str {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s
    }
}
