//! pgvector 0.8's text form of a vector and a halfvec, measured on PG 18.
//!
//! Output is each element's shortest round-trip as a `real` prints it
//! (`[1.2345679e+08,1e-05]`), whatever `extra_float_digits` says. Input takes
//! surrounding white space, and each element as C's `strtof` reads it: a sign,
//! `.5`, an exponent, hexadecimal, an underflow to 0; past the type's range,
//! NaN, infinity, no element at all, more than 16000, or anything after the
//! `]` are each refused with pgvector's own sentence.

use alloc::string::String;
use alloc::vec::Vec;

use super::EvalError;

const MAX_DIM: usize = 16000;

/// `[1,2.5,-3]`.
pub fn format_vector(cells: &[f32]) -> String {
    let mut out = String::from("[");
    for (i, x) in cells.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&super::format::format_real(*x));
    }
    out.push(']');
    out
}

/// `s` as a vector, or as a halfvec's elements rounded to half precision.
pub(crate) fn read_vector(s: &str, half: bool) -> Result<Vec<f32>, EvalError> {
    crate::bump_counter!(crate::cost_counters::VECTOR_TEXT_PARSES);
    let ty = if half { "halfvec" } else { "vector" };
    // the SQLSTATE follows from the sentence (`sqlstate`); a refusal that is
    // no RAISE keeps the literal's position
    let fail = |detail: String| EvalError::TypeMismatch { detail };
    let syntax = |detail: &str| {
        fail(alloc::format!(
            "invalid input syntax for type {ty}: \"{s}\"{detail}"
        ))
    };
    let b = s.as_bytes();
    let mut at = skip_space(b, 0);
    if b.get(at) != Some(&b'[') {
        return Err(syntax("\nDETAIL:  Vector contents must start with \"[\"."));
    }
    at = skip_space(b, at + 1);
    if b.get(at) == Some(&b']') {
        let message = alloc::format!("{ty} must have at least 1 dimension");
        return Err(fail(message));
    }
    let mut out = Vec::new();
    loop {
        if out.len() == MAX_DIM {
            let message = alloc::format!("{ty} cannot have more than {MAX_DIM} dimensions");
            return Err(fail(message));
        }
        let start = skip_space(b, at);
        let Some((x, end)) = strtof(b, start) else {
            return Err(syntax(""));
        };
        let x = if half {
            super::binop::vectors::to_half(x)
        } else {
            x
        };
        if x.is_infinite() && !infinity_spelled_out(&s[start..end]) {
            let message = alloc::format!("\"{}\" is out of range for type {ty}", &s[start..end]);
            return Err(fail(message));
        }
        if x.is_nan() {
            return Err(fail(alloc::format!("NaN not allowed in {ty}")));
        }
        if x.is_infinite() {
            let message = alloc::format!("infinite value not allowed in {ty}");
            return Err(fail(message));
        }
        out.push(x);
        at = skip_space(b, end);
        match b.get(at) {
            Some(b',') => at += 1,
            Some(b']') => break,
            _ => return Err(syntax("")),
        }
    }
    if skip_space(b, at + 1) != b.len() {
        return Err(syntax("\nDETAIL:  Junk after closing right brace."));
    }
    Ok(out)
}

/// `[1,2]` as a vector, `None` where it is no vector's text.
pub fn parse_vector_text(s: &str) -> Option<Vec<f32>> {
    read_vector(s, false).ok()
}

/// The first position at or after `at` that is not C white space.
fn skip_space(b: &[u8], mut at: usize) -> usize {
    while b
        .get(at)
        .is_some_and(|c| matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'))
    {
        at += 1;
    }
    at
}

/// An `inf` or `infinity` written as such, which is no overflow.
fn infinity_spelled_out(t: &str) -> bool {
    let t = t.trim_start_matches(['+', '-']);
    t.eq_ignore_ascii_case("inf") || t.eq_ignore_ascii_case("infinity")
}

/// The number starting at `at` as `strtof` reads it, and where it ends;
/// `None` where no number starts there.
fn strtof(b: &[u8], at: usize) -> Option<(f32, usize)> {
    let mut i = at;
    let negative = b.get(i) == Some(&b'-');
    if matches!(b.get(i), Some(b'+' | b'-')) {
        i += 1;
    }
    let sign = if negative { -1.0 } else { 1.0 };
    let word = |w: &str| {
        b.get(i..i + w.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(w.as_bytes()))
    };
    if word("infinity") {
        return Some((sign * f32::INFINITY, i + 8));
    }
    if word("inf") {
        return Some((sign * f32::INFINITY, i + 3));
    }
    if word("nan") {
        return Some((f32::NAN, i + 3));
    }
    if word("0x") {
        #[allow(clippy::cast_possible_truncation)]
        return hex(b, i + 2).map(|(x, end)| ((f64::from(sign) * x) as f32, end));
    }
    let digits = |mut j: usize| {
        while b.get(j).is_some_and(u8::is_ascii_digit) {
            j += 1;
        }
        j
    };
    let whole = digits(i);
    let mut end = whole;
    let mut fraction = 0;
    if b.get(end) == Some(&b'.') {
        end = digits(end + 1);
        fraction = end - whole - 1;
    }
    if whole - i + fraction == 0 {
        return None;
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let mut e = end + 1;
        if matches!(b.get(e), Some(b'+' | b'-')) {
            e += 1;
        }
        let after = digits(e);
        if after > e {
            end = after;
        }
    }
    let text = core::str::from_utf8(&b[at..end]).ok()?;
    Some((text.parse().ok()?, end))
}

/// The hexadecimal mantissa and binary exponent after `0x`, as a double.
fn hex(b: &[u8], at: usize) -> Option<(f64, usize)> {
    let mut i = at;
    let mut mantissa = 0.0f64;
    let mut scale = 0i32;
    let mut any = false;
    let mut fraction = false;
    loop {
        match b.get(i) {
            Some(c) if c.is_ascii_hexdigit() => {
                let d = char::from(*c).to_digit(16).expect("a hex digit");
                mantissa = mantissa * 16.0 + f64::from(d);
                if fraction {
                    scale -= 4;
                }
                any = true;
            }
            Some(b'.') if !fraction => fraction = true,
            _ => break,
        }
        i += 1;
    }
    if !any {
        return None;
    }
    if matches!(b.get(i), Some(b'p' | b'P')) {
        let mut e = i + 1;
        let negative = b.get(e) == Some(&b'-');
        if matches!(b.get(e), Some(b'+' | b'-')) {
            e += 1;
        }
        let start = e;
        let mut exp = 0i32;
        while let Some(c) = b.get(e).filter(|c| c.is_ascii_digit()) {
            exp = exp.saturating_mul(10).saturating_add(i32::from(c - b'0'));
            e += 1;
        }
        if e > start {
            scale = scale.saturating_add(if negative { -exp } else { exp });
            i = e;
        }
    }
    Some((mantissa * libm::pow(2.0, f64::from(scale)), i))
}

/// The sentence [`read_vector`] refuses `s` with, if it does.
pub fn input_refusal(s: &str, half: bool) -> Option<String> {
    match read_vector(s, half) {
        Err(EvalError::TypeMismatch { detail }) => Some(detail),
        _ => None,
    }
}

/// The SQLSTATE of a sentence [`read_vector`] refuses with.
pub fn sqlstate(msg: &str) -> Option<&'static str> {
    // past the engine's class prefixes
    let msg = msg.rsplit_once("type mismatch: ").map_or(msg, |(_, m)| m);
    let of_vector = |rest: &str| matches!(rest, "vector" | "halfvec");
    let dimensions = |t: &str| {
        msg.contains(&alloc::format!(
            "dimensions for type {t} must be at least 1"
        )) || msg.contains(&alloc::format!(
            "dimensions for type {t} cannot exceed {MAX_DIM}"
        ))
    };
    if msg.starts_with("invalid input syntax for type vector: ")
        || msg.starts_with("invalid input syntax for type halfvec: ")
    {
        Some("22P02")
    } else if dimensions("vector") || dimensions("halfvec") {
        Some("22023")
    } else if msg
        .split_once("\" is out of range for type ")
        .is_some_and(|(_, t)| of_vector(t))
    {
        Some("22003")
    } else if msg
        .strip_suffix(" must have at least 1 dimension")
        .is_some_and(of_vector)
        || msg
            .strip_prefix("NaN not allowed in ")
            .is_some_and(of_vector)
        || msg
            .strip_prefix("infinite value not allowed in ")
            .is_some_and(of_vector)
    {
        Some("22000")
    } else if msg
        .strip_suffix(" cannot have more than 16000 dimensions")
        .is_some_and(of_vector)
    {
        Some("54000")
    } else {
        None
    }
}
