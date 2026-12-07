//! An integer's text, read as PostgreSQL's integer input reads it.

use crate::EngineError;
use crate::eval::EvalError;

/// `s` as an integer of type `ty` within `range`: PostgreSQL's input error
/// when it is not one, `out of range` for a well-written integer too large
/// for the type, `invalid input syntax` for anything else.
pub(crate) fn int_input(
    s: &str,
    ty: &str,
    range: core::ops::RangeInclusive<i64>,
) -> Result<i64, EngineError> {
    let t = s.trim();
    // parse plain decimals with the sign intact so the minimum fits in i64
    let parsed = t
        .parse::<i64>()
        .ok()
        .or_else(|| crate::conversions::parse_pg_int(t));
    if let Some(n) = parsed.filter(|n| range.contains(n)) {
        return Ok(n);
    }
    // well written but too large: with every digit a zero, it parses
    let hex = t
        .trim_start_matches(['+', '-'])
        .get(..2)
        .is_some_and(|p| p.eq_ignore_ascii_case("0x"));
    let zeroed: alloc::string::String = t
        .char_indices()
        .map(|(i, c)| {
            let prefix = hex && t[..i].trim_start_matches(['+', '-']).len() < 2;
            match c {
                '0'..='9' => '0',
                'a'..='f' | 'A'..='F' if hex && !prefix => '0',
                _ => c,
            }
        })
        .collect();
    if crate::conversions::parse_pg_int(&zeroed).is_some() {
        return Err(EngineError::Eval(EvalError::TypeMismatch {
            detail: alloc::format!("value \"{t}\" is out of range for type {ty}"),
        }));
    }
    Err(crate::conversions::invalid_input_syntax(ty, s))
}
