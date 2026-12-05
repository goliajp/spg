//! `regexp_match`, `regexp_matches`, `regexp_replace` and
//! `regexp_split_to_array`: the PostgreSQL functions that return the text a
//! pattern matched, or the text between matches.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

use super::flags::{Opts, compile_with, prepare};
use super::{Caps, max_group, re_find_caps, scan};
use crate::eval::{EvalError, text_arg};

fn wrong_arity(name: &str, args: &[Value<'_>]) -> EvalError {
    EvalError::WrongArity {
        name: String::from(name),
        types: crate::eval::functions::arg_type_list(args),
    }
}

/// One match as `regexp_match` / `regexp_matches` report it: the capture
/// groups when the pattern has any (a group that did not take part is
/// NULL), otherwise the whole match.
fn match_array(
    chars: &[char],
    span: (usize, usize),
    caps: &Caps,
    ngroups: usize,
) -> Value<'static> {
    if ngroups == 0 {
        return Value::TextArray(alloc::vec![Some(chars[span.0..span.1].iter().collect())]);
    }
    Value::TextArray(
        (1..=ngroups)
            .map(|g| caps[g].map(|(a, b)| chars[a..b].iter().collect()))
            .collect(),
    )
}

/// `regexp_matches(s, pat[, flags])` as an array of every reported match
/// flattened into one; the set-returning form is `regexp_matches_rows`.
pub(in crate::eval) fn regexp_matches(
    args: &[Value<'_>],
    ascii: bool,
) -> Result<Value<'static>, EvalError> {
    if !matches!(args.len(), 2 | 3) {
        return Err(wrong_arity("regexp_matches", args));
    }
    if args.iter().any(|a| matches!(a, Value::Null)) {
        return Ok(Value::Null);
    }
    let mut out: Vec<Option<String>> = Vec::new();
    for row in regexp_matches_rows(args, ascii)? {
        if let Value::TextArray(items) = row {
            out.extend(items);
        }
    }
    Ok(Value::TextArray(out))
}

/// `regexp_matches` as the set-returning function it is in PG: one row per
/// match, the first match only unless the flags carry `g`; no rows when an
/// argument is NULL.
pub(crate) fn regexp_matches_rows(
    args: &[Value<'_>],
    ascii: bool,
) -> Result<Vec<Value<'static>>, EvalError> {
    if !matches!(args.len(), 2 | 3) {
        return Err(wrong_arity("regexp_matches", args));
    }
    let Some((chars, node, global)) = prepare(args, 2, "regexp_matches", true, ascii)? else {
        return Ok(Vec::new());
    };
    let ngroups = max_group(&node);
    let mut rows: Vec<Value<'static>> = Vec::new();
    for m in scan(&node, &chars, 0, Some(ngroups)) {
        let (span, caps) = m?;
        rows.push(match_array(&chars, span, &caps, ngroups));
        if !global {
            break;
        }
    }
    Ok(rows)
}

/// `regexp_match(s, pat[, flags])`: the first match as `regexp_matches`
/// reports one, or NULL when nothing matches.
pub(in crate::eval) fn regexp_match(
    args: &[Value<'_>],
    ascii: bool,
) -> Result<Value<'static>, EvalError> {
    if !matches!(args.len(), 2 | 3) {
        return Err(wrong_arity("regexp_match", args));
    }
    let Some((chars, node, _)) = prepare(args, 2, "regexp_match", false, ascii)? else {
        return Ok(Value::Null);
    };
    let ngroups = max_group(&node);
    match re_find_caps(&node, &chars, 0, ngroups)? {
        Some((span, caps)) => Ok(match_array(&chars, span, &caps, ngroups)),
        None => Ok(Value::Null),
    }
}

fn int_arg(v: &Value<'_>, fname: &str) -> Result<Option<i64>, EvalError> {
    match v {
        Value::Null => Ok(None),
        Value::SmallInt(n) => Ok(Some(i64::from(*n))),
        Value::Int(n) => Ok(Some(i64::from(*n))),
        Value::BigInt(n) => Ok(Some(*n)),
        _ => Err(EvalError::TypeMismatch {
            detail: alloc::format!("{fname}(): integer arg required"),
        }),
    }
}

/// `regexp_replace` in both PG shapes: `(source, pattern, replacement
/// [, flags])` and `(source, pattern, replacement, start [, N [, flags]])`
/// (an integer 4th argument selects the second). N = 0 replaces every match
/// from `start`, N >= 1 exactly the Nth; without N the `g` flag replaces
/// every match and its absence the first.
pub(in crate::eval) fn regexp_replace(
    args: &[Value<'_>],
    ascii: bool,
) -> Result<Value<'static>, EvalError> {
    if args.len() < 3 || args.len() > 6 {
        return Err(wrong_arity("regexp_replace", args));
    }
    let is_int = |v: &Value<'_>| matches!(v, Value::SmallInt(_) | Value::Int(_) | Value::BigInt(_));
    let name = "regexp_replace";
    let (start_1based, nth, flags_at) = match args.len() {
        3 => (Some(1), None, 3),
        4 if is_int(&args[3]) => (int_arg(&args[3], name)?, None, 4),
        4 => (Some(1), None, 3),
        _ => (int_arg(&args[3], name)?, int_arg(&args[4], name)?, 5),
    };
    if args[..3].iter().any(|a| matches!(a, Value::Null))
        || start_1based.is_none()
        || (args.len() >= 5 && nth.is_none())
    {
        return Ok(Value::Null);
    }
    let start_1based = start_1based.expect("checked above");
    if start_1based < 1 {
        return Err(EvalError::TypeMismatch {
            detail: alloc::format!("invalid value for parameter \"start\": {start_1based}"),
        });
    }
    if let Some(n) = nth.filter(|n| *n < 0) {
        return Err(EvalError::TypeMismatch {
            detail: alloc::format!("invalid value for parameter \"n\": {n}"),
        });
    }
    let Some((chars, node, g)) = prepare(args, flags_at, name, true, ascii)? else {
        return Ok(Value::Null);
    };
    let repl = text_arg(&args[2])?.expect("checked above");
    let global = nth == Some(0) || (nth.is_none() && g);
    let nth_target = nth.filter(|n| *n >= 1);
    let ngroups = max_group(&node);
    let mut out = String::with_capacity(chars.len());
    let start_idx = ((start_1based - 1) as usize).min(chars.len());
    out.extend(chars[..start_idx].iter());
    // `copied` is how far the source has been written out; it trails the
    // search position after an empty match, so the character the search
    // steps over is still copied.
    let mut copied = start_idx;
    let found = scan(&node, &chars, start_idx, Some(ngroups));
    for (hits, m) in (1i64..).zip(found) {
        let ((s_pos, e_pos), caps) = m?;
        if nth_target.is_none_or(|n| hits == n) {
            out.extend(chars[copied..s_pos].iter());
            expand_replacement(&repl, &chars, (s_pos, e_pos), &caps, &mut out);
            copied = e_pos;
        }
        if nth_target.map_or(!global, |n| hits == n) {
            break;
        }
    }
    out.extend(chars[copied..].iter());
    Ok(Value::text(out))
}

/// Expand a `regexp_replace` replacement string, substituting `\1`..`\9` with
/// the matched group text (empty when the group did not participate), `\&`
/// with the whole match, and `\\` with a literal backslash. A backslash before
/// any other character keeps that character verbatim (PG drops the backslash).
fn expand_replacement(
    repl: &str,
    chars: &[char],
    whole: (usize, usize),
    caps: &Caps,
    out: &mut String,
) {
    let rep: Vec<char> = repl.chars().collect();
    let mut i = 0;
    while i < rep.len() {
        if rep[i] == '\\' && i + 1 < rep.len() {
            let c = rep[i + 1];
            if let Some(d) = c.to_digit(10) {
                let g = d as usize;
                if g == 0 {
                    out.extend(chars[whole.0..whole.1].iter());
                } else if let Some(Some((a, b))) = caps.get(g) {
                    out.extend(chars[*a..*b].iter());
                }
                // A `\N` for a non-participating / out-of-range group expands
                // to nothing, matching PG.
            } else if c == '&' {
                out.extend(chars[whole.0..whole.1].iter());
            } else {
                out.push(c);
            }
            i += 2;
        } else {
            out.push(rep[i]);
            i += 1;
        }
    }
}

/// `regexp_split_to_array(s, pat[, flags])`: the pieces between matches.
pub(in crate::eval) fn regexp_split_to_array(
    args: &[Value<'_>],
    ascii: bool,
) -> Result<Value<'static>, EvalError> {
    if !matches!(args.len(), 2 | 3) {
        return Err(wrong_arity("regexp_split_to_array", args));
    }
    let Some((chars, node, _)) = prepare(args, 2, "regexp_split_to_array", false, ascii)? else {
        return Ok(Value::Null);
    };
    let mut out: Vec<Option<String>> = Vec::new();
    let mut piece_start = 0usize;
    // PG skips an empty match at either end of the text or right where the
    // previous piece ended, so `x*` splits 'abc' into its characters.
    for m in scan(&node, &chars, 0, None) {
        let ((s_pos, e_pos), _) = m?;
        if s_pos < chars.len() && e_pos > piece_start {
            out.push(Some(chars[piece_start..s_pos].iter().collect()));
            piece_start = e_pos;
        }
    }
    out.push(Some(chars[piece_start..].iter().collect()));
    Ok(Value::TextArray(out))
}

/// v7.38 (read01, T7) — `substring(string FROM pattern)`: PG returns the first
/// capturing group's text when the pattern has one, otherwise the whole match;
/// SQL NULL when nothing matches (or the first group did not participate).
pub(in crate::eval) fn substring_pattern(
    text: &str,
    pat: &str,
    ascii: bool,
) -> Result<Value<'static>, EvalError> {
    let node = compile_with(
        pat,
        Opts {
            ascii,
            ..Opts::DEFAULT
        },
    )?;
    let chars: Vec<char> = text.chars().collect();
    let ngroups = max_group(&node);
    match re_find_caps(&node, &chars, 0, ngroups)? {
        Some(((s_pos, e_pos), caps)) => {
            if ngroups == 0 {
                Ok(Value::text(chars[s_pos..e_pos].iter().collect::<String>()))
            } else {
                match caps.get(1).copied().flatten() {
                    Some((a, b)) => Ok(Value::text(chars[a..b].iter().collect::<String>())),
                    None => Ok(Value::Null),
                }
            }
        }
        None => Ok(Value::Null),
    }
}
