//! Exact numeric arithmetic and the text conversions the jsonpath item
//! methods use (PG18's numeric_in / int8in / float8in / parse_bool rules).

use alloc::string::String;

use spg_storage::bignum::BigNumeric;

fn big(v: i128) -> BigNumeric {
    BigNumeric::from_i128(v, 0)
}

/// `[+-]digits[.digits][e[+-]digits]`, also `1.` and `.5`; the scale is
/// numeric_in's display scale (fraction digits minus exponent, at least 0)
pub(crate) fn parse_decimal(text: &str) -> Option<BigNumeric> {
    let (mant, exp) = match text.find(['e', 'E']) {
        Some(i) => (&text[..i], text[i + 1..].parse::<i64>().ok()?),
        None => (text, 0),
    };
    let (neg, body) = match mant.as_bytes().first() {
        Some(b'-') => (true, &mant[1..]),
        Some(b'+') => (false, &mant[1..]),
        _ => (false, mant),
    };
    let (int_part, frac) = body.split_once('.').unwrap_or((body, ""));
    if (int_part.is_empty() && frac.is_empty())
        || !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    if exp.abs() > 100_000 {
        return None;
    }
    let mut digits = String::with_capacity(int_part.len() + frac.len() + 8);
    digits.push_str(int_part);
    digits.push_str(frac);
    let mut point = i64::try_from(int_part.len()).ok()? + exp;
    if point < 0 {
        let pad = usize::try_from(-point).ok()?;
        digits.insert_str(0, &"0".repeat(pad));
        point = 0;
    }
    let point = usize::try_from(point).ok()?;
    if digits.len() < point {
        digits.push_str(&"0".repeat(point - digits.len()));
    }
    let scale = (i64::try_from(frac.len()).ok()? - exp).max(0);
    let scale = usize::try_from(scale).ok()?;
    let mut s = String::new();
    if neg {
        s.push('-');
    }
    s.push_str(if point == 0 { "0" } else { &digits[..point] });
    if scale > 0 {
        let mut f = String::from(&digits[point..]);
        while f.len() < scale {
            f.push('0');
        }
        f.truncate(scale);
        s.push('.');
        s.push_str(&f);
    }
    BigNumeric::from_decimal_str(&s)
}

pub(crate) enum NumIn {
    Finite(BigNumeric),
    NanOrInf,
}

fn radix_int(body: &str) -> Option<BigNumeric> {
    let lower = body.to_ascii_lowercase();
    let radix = match lower.get(..2)? {
        "0x" => 16,
        "0o" => 8,
        "0b" => 2,
        _ => return None,
    };
    let digits = &lower[2..];
    let digits = underscores_ok(digits)?;
    if digits.is_empty() {
        return None;
    }
    let base = big(i128::from(radix));
    let mut acc = big(0);
    for c in digits.chars() {
        acc = acc.mul(&base).add(&big(i128::from(c.to_digit(radix)?)));
    }
    Some(acc)
}

/// digit-group underscores are allowed only between two digits
fn underscores_ok(s: &str) -> Option<String> {
    let b = s.as_bytes();
    for (i, c) in b.iter().enumerate() {
        if *c == b'_'
            && !(i > 0
                && i + 1 < b.len()
                && b[i - 1].is_ascii_alphanumeric()
                && b[i + 1].is_ascii_alphanumeric())
        {
            return None;
        }
    }
    Some(s.replace('_', ""))
}

fn split_sign(s: &str) -> (bool, &str) {
    match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    }
}

/// numeric_in: surrounding blanks, sign, NaN / Infinity, radix integers
pub(crate) fn numeric_in(text: &str) -> Option<NumIn> {
    let t = text.trim_matches(|c: char| c.is_ascii_whitespace());
    let (neg, body) = split_sign(t);
    let lower = body.to_ascii_lowercase();
    if lower == "nan" && body.len() == t.len() {
        return Some(NumIn::NanOrInf);
    }
    if lower == "infinity" || lower == "inf" {
        return Some(NumIn::NanOrInf);
    }
    if let Some(v) = radix_int(body) {
        return Some(NumIn::Finite(if neg { v.neg() } else { v }));
    }
    let clean = underscores_ok(body)?;
    if clean.starts_with(['+', '-']) {
        return None;
    }
    let v = parse_decimal(&clean)?;
    Some(NumIn::Finite(if neg { v.neg() } else { v }))
}

/// int8in / int4in: blanks, sign, decimal or radix digits, no fraction
pub(crate) fn int_in(text: &str, bits: u32) -> Option<i64> {
    let t = text.trim_matches(|c: char| c.is_ascii_whitespace());
    let (neg, body) = split_sign(t);
    let v = match radix_int(body) {
        Some(v) => v,
        None => {
            let clean = underscores_ok(body)?;
            if clean.is_empty() || !clean.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            BigNumeric::from_decimal_str(&clean)?
        }
    };
    let v = if neg { v.neg() } else { v };
    fits(&v, bits)
}

fn fits(v: &BigNumeric, bits: u32) -> Option<i64> {
    let n = v.to_i128()?;
    let lim = 1i128 << (bits - 1);
    (n >= -lim && n < lim).then_some(n as i64)
}

/// numeric_int8 / numeric_int4: round half away from zero, then range check
pub(crate) fn round_to_int(v: &BigNumeric, bits: u32) -> Option<i64> {
    fits(&v.round_to(0), bits)
}

/// truncate toward zero to an int4 (array subscripts)
pub(crate) fn trunc_to_i32(v: &BigNumeric) -> Option<i32> {
    let t = trunc(v);
    fits(&t, 32).map(|n| n as i32)
}

pub(crate) fn trunc(v: &BigNumeric) -> BigNumeric {
    let scale = v.scale();
    if scale == 0 {
        return v.clone();
    }
    let mut ten_pow = String::from("1");
    ten_pow.push_str(&"0".repeat(usize::from(scale)));
    let divisor = BigNumeric::from_decimal_str(&ten_pow).expect("power of ten");
    v.div_rem_int(&divisor).0
}

pub(crate) fn floor(v: &BigNumeric) -> BigNumeric {
    let t = trunc(v);
    if v.parts().0 && t.cmp(v) != core::cmp::Ordering::Equal {
        t.sub(&big(1))
    } else {
        t
    }
}

pub(crate) fn ceil(v: &BigNumeric) -> BigNumeric {
    let t = trunc(v);
    if !v.parts().0 && t.cmp(v) != core::cmp::Ordering::Equal {
        t.add(&big(1))
    } else {
        t
    }
}

pub(crate) fn abs(v: &BigNumeric) -> BigNumeric {
    if v.parts().0 { v.neg() } else { v.clone() }
}

/// the four exact operations plus modulo; None is division by zero
pub(crate) fn arith(op: super::ast::Op, a: &BigNumeric, b: &BigNumeric) -> Option<BigNumeric> {
    use super::ast::Op;
    Some(match op {
        Op::Add => a.add(b),
        Op::Sub => a.sub(b),
        Op::Mul => a.mul(b),
        Op::Div => {
            if b.is_zero() {
                return None;
            }
            let scale = crate::numeric::division_display_scale_big(a, b);
            a.div(b, scale)?
        }
        Op::Mod => {
            if b.is_zero() {
                return None;
            }
            let scale = a.scale().max(b.scale());
            let (x, y) = (a.round_to(scale), b.round_to(scale));
            let (_, rem) = x.div_rem_int(&y);
            let (neg, limbs, _) = rem.parts();
            BigNumeric::from_parts(neg, limbs.to_vec(), scale)
        }
        _ => unreachable!("not an arithmetic operator"),
    })
}

/// float8in: surrounding blanks, NaN / Infinity spellings, range errors
pub(crate) fn float8_in(text: &str) -> Result<f64, ()> {
    let t = text.trim_matches(|c: char| c.is_ascii_whitespace());
    let (_, body) = split_sign(t);
    let lower = body.to_ascii_lowercase();
    if matches!(lower.as_str(), "nan" | "infinity" | "inf") {
        return t.parse::<f64>().map_err(|_| ());
    }
    if !body
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'))
    {
        return Err(());
    }
    let v: f64 = t.parse().map_err(|_| ())?;
    let mantissa_nonzero = body
        .split(['e', 'E'])
        .next()
        .is_some_and(|m| m.bytes().any(|b| (b'1'..=b'9').contains(&b)));
    if v.is_infinite() || (v == 0.0 && mantissa_nonzero) {
        return Err(());
    }
    Ok(v)
}

/// float8_numeric: the value printed with 15 significant digits
pub(crate) fn float8_numeric(v: f64) -> BigNumeric {
    let s = alloc::format!("{v:.14e}");
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let mant = if mant.contains('.') {
        mant.trim_end_matches('0').trim_end_matches('.')
    } else {
        mant
    };
    parse_decimal(&alloc::format!("{mant}e{exp}")).unwrap_or_else(|| big(0))
}

/// PG's parse_bool: case-insensitive prefixes of true/false/yes/no, on/off, 1/0
pub(crate) fn parse_bool(text: &str) -> Option<bool> {
    let l = text.to_ascii_lowercase();
    let pre = |word: &str, min: usize| l.len() >= min && word.starts_with(l.as_str());
    if pre("true", 1) || pre("yes", 1) || l == "1" || l == "on" {
        return Some(true);
    }
    if pre("false", 1) || pre("no", 1) || l == "0" || pre("off", 2) {
        return Some(false);
    }
    None
}
