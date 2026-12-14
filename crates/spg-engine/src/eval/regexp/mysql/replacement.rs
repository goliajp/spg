//! ICU's replacement text and capture-group names, as MySQL's
//! REGEXP_REPLACE reads them: `$` and a decimal digit of any script names
//! a group by number, `${name}` by the name a `(?<name>…)` group gave it.

use alloc::string::String;

use super::super::Caps;
use super::super::flags::Groups;
use super::{out_of_bounds, quantifier_without_operand, raised};
use crate::eval::EvalError;

/// The zero of each run of ten decimal digits (Unicode category Nd).
#[rustfmt::skip]
static ZEROS: &[u32] = &[
    0x30, 0x660, 0x6F0, 0x7C0, 0x966, 0x9E6, 0xA66, 0xAE6, 0xB66, 0xBE6, 0xC66, 0xCE6, 0xD66, 0xDE6, 0xE50, 0xED0, 0xF20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10, 0x104A0, 0x10D30, 0x10D40, 0x11066, 0x110F0, 0x11136, 0x111D0, 0x112F0, 0x11450, 0x114D0, 0x11650, 0x116C0, 0x116D0, 0x116DA, 0x11730, 0x118E0, 0x11950, 0x11BF0, 0x11C50, 0x11D50, 0x11DA0, 0x11DE0, 0x11F50, 0x16130, 0x16A60, 0x16AC0, 0x16B50, 0x16D70, 0x1CCF0, 0x1D7CE, 0x1D7D8, 0x1D7E2, 0x1D7EC, 0x1D7F6, 0x1E140, 0x1E2F0, 0x1E4F0, 0x1E5F1, 0x1E950, 0x1FBF0,
];

/// A decimal digit's value, in any script: `１` is 1.
fn digit(c: char) -> Option<usize> {
    let c = u32::from(c);
    let zero = ZEROS[ZEROS.partition_point(|&z| z <= c).checked_sub(1)?];
    usize::try_from(c - zero).ok().filter(|&d| d < 10)
}

fn invalid_name() -> EvalError {
    raised("HY000", "A capture group has an invalid name.".into())
}

/// Where a `(?<name>` group's pattern starts, `from` being the name's
/// first character: a letter, then letters and digits, then `>`. The name
/// is recorded with the number the group takes; a name given twice, even
/// in another alternative, is error 3887.
pub(in crate::eval::regexp) fn named_group(
    chars: &[char],
    from: usize,
    groups: &mut Groups,
) -> Result<usize, EvalError> {
    if !chars.get(from).is_some_and(char::is_ascii_alphabetic) {
        return Err(quantifier_without_operand(&chars[..from]));
    }
    let end = from
        + chars[from..]
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric())
            .count();
    let name: String = chars[from..end].iter().collect();
    if chars.get(end) != Some(&'>') || groups.names.iter().any(|(n, _)| *n == name) {
        return Err(invalid_name());
    }
    groups.names.push((name, groups.next));
    Ok(end + 1)
}

/// The group a `$` at `with[at]` names, and where the text after it
/// starts: more digits join while the number stays a group, so `$10` beside
/// one group is group 1 and a `0`; a group past the last is error 3686, a
/// name no group has, or `$` before anything else, 3887.
fn group_at(
    with: &[char],
    at: usize,
    groups: usize,
    names: &[(String, usize)],
) -> Result<(usize, usize), EvalError> {
    if with.get(at + 1) == Some(&'{') {
        let close = with[at + 2..]
            .iter()
            .position(|&c| c == '}')
            .ok_or_else(invalid_name)?;
        let name: String = with[at + 2..at + 2 + close].iter().collect();
        let (_, g) = names
            .iter()
            .find(|(n, _)| *n == name)
            .ok_or_else(invalid_name)?;
        return Ok((*g, at + 3 + close));
    }
    let mut g = with
        .get(at + 1)
        .copied()
        .and_then(digit)
        .ok_or_else(invalid_name)?;
    let mut next = at + 2;
    while let Some(d) = with
        .get(next)
        .copied()
        .and_then(digit)
        .filter(|d| g * 10 + d <= groups)
    {
        g = g * 10 + d;
        next += 1;
    }
    if g > groups {
        return Err(out_of_bounds());
    }
    Ok((g, next))
}

/// ICU's replacement: a backslash takes the next character as it is, a lone
/// one at the end is dropped, and `$` names a group (`$0` the match).
pub(super) fn expand(
    with: &[char],
    s: &[char],
    whole: (usize, usize),
    (caps, groups, names): (&Caps, usize, &[(String, usize)]),
    out: &mut String,
) -> Result<(), EvalError> {
    let mut i = 0;
    while i < with.len() {
        match with[i] {
            '\\' => {
                out.extend(with.get(i + 1));
                i += 2;
            }
            '$' => {
                let (g, next) = group_at(with, i, groups, names)?;
                i = next;
                let span = if g == 0 {
                    Some(whole)
                } else {
                    caps.get(g).copied().flatten()
                };
                if let Some((a, b)) = span {
                    out.extend(&s[a..b]);
                }
            }
            ch => {
                out.push(ch);
                i += 1;
            }
        }
    }
    Ok(())
}
