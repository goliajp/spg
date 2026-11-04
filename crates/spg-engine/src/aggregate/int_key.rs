//! The decimal text of an integer in a hash key, written without the
//! formatter: a key is encoded for every row a GROUP BY, DISTINCT, join
//! or uniqueness check reads, and `write!` costs several times the digits.

use alloc::string::String;

/// Appends `tag`, the decimal digits of `n` and `|`, the same bytes as
/// `write!(out, "{tag}{n}|")`.
pub(crate) fn push_int(out: &mut String, tag: char, n: i64) {
    out.push(tag);
    if n < 0 {
        out.push('-');
    }
    let mut u = n.unsigned_abs();
    let mut digits = [0u8; 20];
    let mut i = digits.len();
    loop {
        i -= 1;
        digits[i] = b'0' + (u % 10) as u8;
        u /= 10;
        if u == 0 {
            break;
        }
    }
    out.extend(digits[i..].iter().map(|&d| char::from(d)));
    out.push('|');
}

#[cfg(test)]
mod tests {
    use super::{String, push_int};
    use alloc::format;

    #[test]
    fn matches_the_formatter() {
        for n in [0, 7, -7, 10, -10, 99, 100, -32768, i64::MAX, i64::MIN] {
            let mut out = String::new();
            push_int(&mut out, 'I', n);
            assert_eq!(out, format!("I{n}|"));
        }
    }
}
