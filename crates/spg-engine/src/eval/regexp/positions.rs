//! `regexp_like`, `regexp_count`, `regexp_instr` and `regexp_substr`: the
//! PostgreSQL 15+ functions that answer whether, how often and where a
//! pattern matches. None of them takes the `g` flag.

use alloc::string::String;

use spg_storage::Value;

use super::flags::prepare;
use super::{MATCHALL_SAFE_LEN, matchall_length_bounds, max_group, re_find, scan};
use crate::eval::EvalError;

fn wrong_arity(name: &str, args: &[Value<'_>]) -> EvalError {
    EvalError::WrongArity {
        name: String::from(name),
        types: crate::eval::functions::arg_type_list(args),
    }
}

/// The integer argument at `idx`, `default` when absent; `Ok(None)` when it
/// is NULL, so the call answers NULL.
fn int_at(
    args: &[Value<'_>],
    idx: usize,
    default: i64,
    fname: &str,
) -> Result<Option<i64>, EvalError> {
    match args.get(idx) {
        None => Ok(Some(default)),
        Some(Value::Null) => Ok(None),
        Some(Value::SmallInt(n)) => Ok(Some(i64::from(*n))),
        Some(Value::Int(n)) => Ok(Some(i64::from(*n))),
        Some(Value::BigInt(n)) => Ok(Some(*n)),
        Some(_) => Err(EvalError::TypeMismatch {
            detail: alloc::format!("{fname}(): integer arg required"),
        }),
    }
}

fn bad_param(name: &str, v: i64) -> EvalError {
    EvalError::TypeMismatch {
        detail: alloc::format!("invalid value for parameter \"{name}\": {v}"),
    }
}

/// `regexp_instr(source, pattern [, start [, N [, endoption [, flags
/// [, subexpr]]]]])`: the 1-based position where the Nth match (or its
/// `subexpr` group) starts, or ends with endoption 1; 0 when there is none.
pub(in crate::eval) fn regexp_instr(
    args: &[Value<'_>],
    ascii: bool,
) -> Result<Value<'static>, EvalError> {
    let name = "regexp_instr";
    if args.len() < 2 || args.len() > 7 {
        return Err(wrong_arity(name, args));
    }
    let (Some(start), Some(nth), Some(endoption), Some(subexpr)) = (
        int_at(args, 2, 1, name)?,
        int_at(args, 3, 1, name)?,
        int_at(args, 4, 0, name)?,
        int_at(args, 6, 0, name)?,
    ) else {
        return Ok(Value::Null);
    };
    if args[..2].iter().any(|a| matches!(a, Value::Null)) {
        return Ok(Value::Null);
    }
    if start < 1 {
        return Err(bad_param("start", start));
    }
    if nth < 1 {
        return Err(bad_param("n", nth));
    }
    if !(0..=1).contains(&endoption) {
        return Err(bad_param("endoption", endoption));
    }
    if subexpr < 0 {
        return Err(bad_param("subexpr", subexpr));
    }
    let Some((chars, node, _)) = prepare(args, 5, name, false, ascii)? else {
        return Ok(Value::Null);
    };
    let ngroups = max_group(&node);
    let found = scan(&node, &chars, (start - 1) as usize, Some(ngroups));
    for (hits, m) in (1i64..).zip(found) {
        let ((s_pos, e_pos), caps) = m?;
        if hits == nth {
            let span = if subexpr > 0 {
                match caps.get(subexpr as usize).copied().flatten() {
                    Some(sp) => sp,
                    None => return Ok(Value::Int(0)),
                }
            } else {
                (s_pos, e_pos)
            };
            let idx = if endoption == 1 { span.1 } else { span.0 };
            return Ok(Value::Int((idx + 1) as i32));
        }
    }
    Ok(Value::Int(0))
}

/// `regexp_substr(source, pattern [, start [, N [, flags [, subexpr]]]])`:
/// the Nth match as text, NULL when there is none.
pub(in crate::eval) fn regexp_substr(
    args: &[Value<'_>],
    ascii: bool,
) -> Result<Value<'static>, EvalError> {
    let name = "regexp_substr";
    if args.len() < 2 || args.len() > 5 {
        return Err(wrong_arity(name, args));
    }
    let (Some(start), Some(nth)) = (int_at(args, 2, 1, name)?, int_at(args, 3, 1, name)?) else {
        return Ok(Value::Null);
    };
    if args[..2].iter().any(|a| matches!(a, Value::Null)) {
        return Ok(Value::Null);
    }
    if start < 1 {
        return Err(bad_param("start", start));
    }
    if nth < 1 {
        return Err(bad_param("n", nth));
    }
    let Some((chars, node, _)) = prepare(args, 4, name, false, ascii)? else {
        return Ok(Value::Null);
    };
    let mut found = scan(&node, &chars, (start - 1) as usize, None);
    if let Some(m) = found.nth((nth - 1) as usize) {
        let ((s_pos, e_pos), _) = m?;
        return Ok(Value::text(chars[s_pos..e_pos].iter().collect::<String>()));
    }
    Ok(Value::Null)
}

/// `regexp_like(source, pattern [, flags])`, which also backs `~` and `~*`
/// when the pattern is not a literal (a literal one compiles once, see
/// `CompiledRe`).
pub(in crate::eval) fn regexp_like(
    args: &[Value<'_>],
    ascii: bool,
) -> Result<Value<'static>, EvalError> {
    if args.len() < 2 || args.len() > 3 {
        return Err(wrong_arity("regexp_like", args));
    }
    let Some((chars, node, _)) = prepare(args, 2, "regexp_like", false, ascii)? else {
        return Ok(Value::Null);
    };
    // a fully anchored dot-run matches by length alone; the length gate keeps
    // the answer identical to the backtracker's, step budget included
    if let Some((min, max)) = matchall_length_bounds(&node) {
        let len = chars.len();
        if (len as u64) <= MATCHALL_SAFE_LEN {
            return Ok(Value::Bool(min <= len && max.is_none_or(|mx| len <= mx)));
        }
    }
    Ok(Value::Bool(re_find(&node, &chars, 0)?.is_some()))
}

/// `regexp_count(source, pattern [, start [, flags]])`: how many matches
/// there are from `start` on.
pub(in crate::eval) fn regexp_count(
    args: &[Value<'_>],
    ascii: bool,
) -> Result<Value<'static>, EvalError> {
    if args.len() < 2 || args.len() > 4 {
        return Err(wrong_arity("regexp_count", args));
    }
    let start = match args.get(2) {
        None => 1,
        Some(Value::Null) => return Ok(Value::Null),
        Some(Value::Int(n)) => i64::from(*n),
        Some(Value::BigInt(n)) => *n,
        Some(_) => {
            return Err(EvalError::TypeMismatch {
                detail: "regexp_count(): start must be integer".into(),
            });
        }
    };
    if args[..2].iter().any(|a| matches!(a, Value::Null)) {
        return Ok(Value::Null);
    }
    if start < 1 {
        return Err(EvalError::TypeMismatch {
            detail: "regexp_count(): start must be >= 1".into(),
        });
    }
    let Some((chars, node, _)) = prepare(args, 3, "regexp_count", false, ascii)? else {
        return Ok(Value::Null);
    };
    let mut count: i64 = 0;
    for m in scan(&node, &chars, (start - 1) as usize, None) {
        m?;
        count += 1;
    }
    // PG's regexp_count returns integer, not bigint
    Ok(Value::Int(i32::try_from(count).unwrap_or(i32::MAX)))
}
