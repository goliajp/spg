//! The MySQL functions that compare strings as `=` does, by the collation
//! of their arguments: `instr('ab', 'B')` is 2, `strcmp('a', 'A')` 0, and
//! `nullif('a', 'A')` NULL, and the regexp functions ignore case by the
//! same collation (`regexp_like('abc', 'B')` is 1). `json_quote` refuses an
//! argument of the binary character set. Measured on MySQL 9.7.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;

use spg_sql::ast::{BinOp, Expr};
use spg_storage::{Row, Value};

use super::{EvalContext, EvalError, eval_expr};
use crate::collate::TextCompare;

/// Whether `name` is one of them, in a MySQL session.
pub(super) fn is_one(name: &str, ctx: &EvalContext<'_>) -> bool {
    ctx.mysql_dialect
        && [
            "field",
            "find_in_set",
            "instr",
            "json_quote",
            "locate",
            "nullif",
            "position",
            "regexp_instr",
            "regexp_like",
            "regexp_replace",
            "regexp_substr",
            "strcmp",
        ]
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n))
}

/// The call's value; `None` when the function by value answers it: the
/// arguments are not all strings, or compare byte for byte.
pub(super) fn call(
    name: &str,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    // an older release's log quoted any argument
    if let [arg] = args
        && name.eq_ignore_ascii_case("json_quote")
        && !crate::replay_mode::older_release()
    {
        return json_quote(arg, row, ctx).map(Some);
    }
    let [first, second, ..] = args else {
        return Ok(None);
    };
    if name.eq_ignore_ascii_case("nullif") && args.len() == 2 {
        return nullif(first, second, row, ctx).map(Some);
    }
    let mut values = Vec::with_capacity(args.len());
    for a in args {
        values.push(eval_expr(a, row, ctx)?);
    }
    let lower = name.to_ascii_lowercase();
    // a search goes by the string searched, whatever the one sought is; an
    // older release's log replays the collation of both
    let older = crate::replay_mode::older_release();
    let by = match lower.as_str() {
        _ if older => super::resolve::text_compare_of(first, second, ctx),
        "instr" | "position" => super::resolve::text_compare_of(first, first, ctx),
        "locate" => super::resolve::text_compare_of(second, second, ctx),
        _ => super::resolve::text_compare_of(first, second, ctx),
    };
    if lower.starts_with("regexp_")
        && let Some(v) = super::regexp::mysql::call(&lower, &values, by.fold_case, args, ctx)
    {
        return v.map(Some);
    }
    let found = match lower.as_str() {
        "strcmp" => strcmp(&values, &by),
        "field" => field(&values, &by),
        "find_in_set" if by.fold_case => find_in_set(&values),
        "instr" | "position" if by.fold_case => search(values.first(), values.get(1), None, !older),
        "locate" if by.fold_case => search(values.get(1), values.first(), values.get(2), !older),
        _ => None,
    };
    match found {
        Some(v) => Ok(Some(v)),
        None => super::apply_function(name, &values, ctx).map(Some),
    }
}

/// MySQL quotes a character string only: a binary string, whose bytes
/// have no character set, and any other type are refused.
fn json_quote(
    arg: &Expr,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let value = eval_expr(arg, row, ctx)?;
    let binary = match arg {
        Expr::Collate { collation, .. } => collation.eq_ignore_ascii_case("binary"),
        other => super::resolve::is_binary_coerced(other),
    };
    let detail = match value {
        Value::Null => return Ok(Value::Null),
        Value::Bytes(_) => JSON_OF_BINARY,
        Value::Text(_) if binary => JSON_OF_BINARY,
        Value::Text(_) => return super::apply_function("json_quote", &[value], ctx),
        _ => "Incorrect type for argument 1 in function json_quote.",
    };
    Err(EvalError::TypeMismatch {
        detail: String::from(detail),
    })
}

const JSON_OF_BINARY: &str =
    "Cannot create a JSON value from a string with CHARACTER SET 'binary'.";

fn nullif(
    a: &Expr,
    b: &Expr,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let equal = Expr::Binary {
        lhs: Box::new(a.clone()),
        op: BinOp::Eq,
        rhs: Box::new(b.clone()),
    };
    if eval_expr(&equal, row, ctx)? == Value::Bool(true) {
        return Ok(Value::Null);
    }
    eval_expr(a, row, ctx)
}

/// `s` as it compares under `by`.
fn key<'a>(s: &'a str, by: &TextCompare) -> Cow<'a, str> {
    let s = if by.pads { s.trim_end_matches(' ') } else { s };
    if by.fold_case {
        Cow::Owned(spg_storage::mysql_ci_fold(s))
    } else {
        Cow::Borrowed(s)
    }
}

/// A character string, or a number or date by its text; a binary string,
/// whose bytes are compared, is none.
fn text<'a>(v: &'a Value<'_>) -> Option<Cow<'a, str>> {
    match v {
        Value::Null | Value::Bytes(_) => None,
        Value::Text(s) => Some(Cow::Borrowed(s.as_ref())),
        other => Some(Cow::Owned(super::value_to_text(other))),
    }
}

fn strcmp(values: &[Value<'_>], by: &TextCompare) -> Option<Value<'static>> {
    let [a, b] = values else {
        return None;
    };
    let (a, b) = (text(a)?, text(b)?);
    let (a, b) = (key(&a, by), key(&b, by));
    Some(Value::Int(
        match by.compare(&a, &b).unwrap_or_else(|| a.cmp(&b)) {
            Ordering::Less => -1,
            Ordering::Equal => 0,
            Ordering::Greater => 1,
        },
    ))
}

fn field(values: &[Value<'_>], by: &TextCompare) -> Option<Value<'static>> {
    let mut found = 0;
    for (i, v) in values.iter().enumerate().skip(1) {
        match (&values[0], v) {
            (Value::Text(a), Value::Text(b)) => {
                if found == 0 && key(a, by) == key(b, by) {
                    found = i32::try_from(i).ok()?;
                }
            }
            (Value::Text(_), Value::Null) => {}
            _ => return None,
        }
    }
    Some(Value::Int(found))
}

fn find_in_set(values: &[Value<'_>]) -> Option<Value<'static>> {
    let [a, list] = values else {
        return None;
    };
    let (a, list) = (text(a)?, text(list)?);
    let a = spg_storage::mysql_ci_fold(&a);
    if list.is_empty() {
        return Some(Value::Int(0));
    }
    let at = list
        .split(',')
        .position(|item| spg_storage::mysql_ci_fold(item) == a);
    Some(Value::Int(at.map_or(0, |i| i as i32 + 1)))
}

/// Where `needle` first is in `hay`, from its character `from` on, case and
/// accents folded; a character may fold to two (`ß` to `ss`), and a match
/// begins at a whole one. A binary `needle` is read as its characters when
/// `read_bytes`.
fn search(
    hay: Option<&Value<'_>>,
    needle: Option<&Value<'_>>,
    from: Option<&Value<'_>>,
    read_bytes: bool,
) -> Option<Value<'static>> {
    // a binary string sought in a character string is read as its characters
    let needle = match needle? {
        Value::Bytes(b) if read_bytes => String::from_utf8_lossy(b),
        other => text(other)?,
    };
    let hay = text(hay?)?;
    let from = match from {
        None => 1,
        Some(Value::SmallInt(n)) => i64::from(*n),
        Some(Value::Int(n)) => i64::from(*n),
        Some(Value::BigInt(n)) => *n,
        Some(_) => return None,
    };
    let Ok(skip) = usize::try_from(from - 1) else {
        return Some(Value::Int(0));
    };
    let needle = spg_storage::mysql_ci_fold(&needle);
    let mut folded = String::new();
    let mut starts = Vec::new();
    let mut buf = [0; 4];
    for c in hay.chars() {
        starts.push(folded.len());
        folded.push_str(&spg_storage::mysql_ci_fold(c.encode_utf8(&mut buf)));
    }
    starts.push(folded.len());
    let at = starts
        .iter()
        .skip(skip)
        .position(|&s| folded[s..].starts_with(needle.as_str()));
    Some(Value::Int(at.map_or(0, |i| (i + skip) as i32 + 1)))
}
