//! The characters MySQL's escape sequences name inside a bracket
//! expression.

use super::super::EvalError;
use super::raised;

/// The character the escape at `chars[*p]`, after its `\`, names; a lone
/// surrogate is no character but can end a range.
pub(super) fn read(chars: &[char], p: &mut usize) -> Result<u32, EvalError> {
    let c = chars[*p];
    *p += 1;
    Ok(match c {
        'a' => 0x07,
        'e' => 0x1B,
        'f' => 0x0C,
        'n' => 0x0A,
        'r' => 0x0D,
        't' => 0x09,
        'c' => match chars.get(*p) {
            Some(&control) => {
                *p += 1;
                u32::from(control) & 0x1F
            }
            None => u32::from(c),
        },
        'x' | 'u' | 'U' => {
            let code = numbered(c, chars, p)?;
            trail_of(code, chars, p).unwrap_or(code)
        }
        '0' => octal(chars, p).ok_or_else(unrecognized)?,
        _ => u32::from(c),
    })
}

/// `\xH`, `\xHH`, `\x{H…}` of up to seven digits, `\uHHHH`, `\UHHHHHHHH`.
fn numbered(kind: char, chars: &[char], p: &mut usize) -> Result<u32, EvalError> {
    let braces = kind == 'x' && chars.get(*p) == Some(&'{');
    let (least, most) = match kind {
        'x' if braces => (1, 7),
        'x' => (1, 2),
        'u' => (4, 4),
        _ => (8, 8),
    };
    *p += usize::from(braces);
    let from = *p;
    let mut code = 0;
    while *p < from + most
        && let Some(digit) = chars.get(*p).and_then(|c| c.to_digit(16))
    {
        code = code << 4 | digit;
        *p += 1;
    }
    let closed = !braces || chars.get(*p) == Some(&'}');
    if *p < from + least || !closed || code > u32::from(char::MAX) {
        return Err(unrecognized());
    }
    *p += usize::from(braces);
    Ok(code)
}

/// The character `lead` makes with the numbered escape at `*p`, when the
/// two are a surrogate pair.
fn trail_of(lead: u32, chars: &[char], p: &mut usize) -> Option<u32> {
    let (0xD800..=0xDBFF, Some('\\'), Some(kind @ ('x' | 'u' | 'U'))) =
        (lead, chars.get(*p), chars.get(*p + 1))
    else {
        return None;
    };
    let mut end = *p + 2;
    let trail = numbered(*kind, chars, &mut end).ok()?;
    if !(0xDC00..=0xDFFF).contains(&trail) {
        return None;
    }
    *p = end;
    Some(0x10000 + ((lead - 0xD800) << 10) + (trail - 0xDC00))
}

/// Up to three octal digits, as many as stay below 256.
fn octal(chars: &[char], p: &mut usize) -> Option<u32> {
    let from = *p;
    let mut code = 0;
    while *p < from + 3
        && let Some(digit) = chars.get(*p).and_then(|c| c.to_digit(8))
        && code * 8 + digit < 256
    {
        code = code * 8 + digit;
        *p += 1;
    }
    (*p > from).then_some(code)
}

fn unrecognized() -> EvalError {
    raised(
        "HY000",
        "Unrecognized escape sequence in regular expression.".into(),
    )
}
