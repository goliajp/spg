//! Counted repetition, the lazy marker, and where a quantifier may stand.

use super::{EvalError, REPEAT_MAX};

/// Does a quantifier (`*`, `+`, `?`, or a well-formed `{m,n}`) start at `p`?
pub(super) fn quantifier_at(chars: &[char], p: usize) -> Result<bool, EvalError> {
    Ok(match chars.get(p) {
        Some('*' | '+' | '?') => true,
        Some('{') => re_parse_bound(chars, &mut p.clone())?.is_some(),
        _ => false,
    })
}

/// Step `*p` past any `(?#…)` comments and return it.
pub(super) fn skip_comments(chars: &[char], p: &mut usize) -> usize {
    while chars.get(*p..*p + 3) == Some(&['(', '?', '#'])
        && let Some(close) = chars[*p..].iter().position(|c| *c == ')')
    {
        *p += close + 1;
    }
    *p
}

/// v7.37.16 Epic Rx P0 — parse a `{m}` / `{m,}` / `{m,n}` counted
/// repetition beginning at `chars[*p] == '{'`.
///
/// * `Ok(Some((min, max)))` — a well-formed bound; `*p` is advanced
///   past the closing `}`. `max == None` means `{m,}` (unbounded).
/// * `Ok(None)` — the text at `*p` is *not* a valid bound; `*p` is
///   left unchanged so the caller keeps `{` as an ordinary literal
///   (PG/ERE semantics).
/// * `Err(..)` — the bound is well-formed but exceeds `REPEAT_MAX`
///   (PG REG_ETOOBIG) or is inverted (`n < m`).
pub(super) fn re_parse_bound(
    chars: &[char],
    p: &mut usize,
) -> Result<Option<(usize, Option<usize>)>, EvalError> {
    debug_assert_eq!(chars.get(*p), Some(&'{'));
    let mut q = *p + 1;
    // Minimum count — at least one digit is required for `{` to open
    // a bound; otherwise it is a literal brace.
    let (min, min_digits) = re_scan_count(chars, &mut q);
    if min_digits == 0 {
        return Ok(None);
    }
    // Optional `,max`.
    let mut max = Some(min);
    if q < chars.len() && chars[q] == ',' {
        q += 1;
        let (m, m_digits) = re_scan_count(chars, &mut q);
        max = if m_digits == 0 { None } else { Some(m) };
    }
    // A bound must close with `}`; anything else falls back to literal.
    if q >= chars.len() || chars[q] != '}' {
        return Ok(None);
    }
    // Well-formed bound — enforce PG's repetition ceiling before we
    // hand a huge count to the matcher.
    let repeat_max = REPEAT_MAX as usize;
    if min > repeat_max || matches!(max, Some(mx) if mx > repeat_max) {
        return Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "invalid regular expression: regular expression is too complex \
                 (repetition count exceeds {REPEAT_MAX})"
            ),
        });
    }
    if let Some(mx) = max {
        if mx < min {
            return Err(EvalError::TypeMismatch {
                detail: "invalid regular expression: {m,n} quantifier with n < m".into(),
            });
        }
    }
    *p = q + 1; // consume through the closing `}`
    Ok(Some((min, max)))
}

/// Scan a run of ASCII digits starting at `*p`, returning the value
/// and the number of digits consumed. The value saturates at
/// `REPEAT_MAX + 1` so an absurdly long digit string (e.g.
/// `{99999999999999999999}`) cannot overflow `usize` — it stays just
/// above the ceiling so the caller rejects it.
fn re_scan_count(chars: &[char], p: &mut usize) -> (usize, usize) {
    let ceiling = REPEAT_MAX as usize + 1;
    let mut val: usize = 0;
    let mut digits = 0usize;
    while *p < chars.len() && chars[*p].is_ascii_digit() {
        let d = (chars[*p] as u8 - b'0') as usize;
        val = val.saturating_mul(10).saturating_add(d).min(ceiling);
        digits += 1;
        *p += 1;
    }
    (val, digits)
}

/// If the character at `*p` is a `?` (a lazy / non-greedy marker
/// immediately after a quantifier), consume it and return `true`;
/// otherwise leave `*p` unchanged and return `false`. The caller sets
/// `greedy = !consume_lazy_suffix(...)`.
pub(super) fn consume_lazy_suffix(chars: &[char], p: &mut usize) -> bool {
    if *p < chars.len() && chars[*p] == '?' {
        *p += 1;
        true
    } else {
        false
    }
}
