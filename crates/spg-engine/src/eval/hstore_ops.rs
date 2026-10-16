//! hstore's operators and functions, as the extension documents them.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::BinOp;
use spg_storage::Value;

use super::EvalError;

type Pairs = Vec<(String, Option<String>)>;

fn bad(detail: impl Into<String>) -> EvalError {
    EvalError::TypeMismatch {
        detail: detail.into(),
    }
}

/// An hstore made of `pairs`, in hstore's order, the first of a repeated
/// key kept.
fn made(mut pairs: Pairs) -> Value<'static> {
    let mut seen: Vec<String> = Vec::new();
    pairs.retain(|(k, _)| {
        let first = !seen.contains(k);
        seen.push(k.clone());
        first
    });
    crate::conversions::hstore_order(&mut pairs);
    Value::Hstore(pairs)
}

fn keys_of(v: &Value<'_>) -> Option<Vec<String>> {
    match v {
        Value::TextArray(items) => Some(items.iter().flatten().cloned().collect()),
        _ => None,
    }
}

/// The other side of an operator whose hstore it is not: a string reads
/// as an hstore, as an untyped constant does there.
fn as_hstore(v: &Value<'_>) -> Result<Option<Pairs>, EvalError> {
    match v {
        Value::Hstore(p) => Ok(Some(p.clone())),
        Value::Text(s) => crate::conversions::parse_hstore_str(s)
            .map(Some)
            .map_err(bad),
        _ => Ok(None),
    }
}

fn contains(big: &[(String, Option<String>)], small: &[(String, Option<String>)]) -> bool {
    small.iter().all(|pair| big.contains(pair))
}

/// `l op r` when an hstore is on the left; `None` for an operator it does
/// not take.
pub(crate) fn binop(
    op: BinOp,
    l: &Value<'_>,
    r: &Value<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let Value::Hstore(h) = l else {
        // `<@` with the hstore on the right
        return match (op, r) {
            (BinOp::JsonContainedBy, Value::Hstore(big)) => Some(
                as_hstore(l).map(|small| Value::Bool(small.is_some_and(|s| contains(big, &s)))),
            ),
            _ => None,
        };
    };
    let get = |k: &str| h.iter().find(|(hk, _)| hk == k).map(|(_, v)| v);
    let has = |k: &str| h.iter().any(|(hk, _)| hk == k);
    Some(Ok(match (op, r) {
        (_, Value::Null) => Value::Null,
        (BinOp::JsonGet, Value::Text(k)) => {
            get(k).cloned().flatten().map_or(Value::Null, Value::text)
        }
        (BinOp::JsonGet, Value::TextArray(ks)) => Value::TextArray(
            ks.iter()
                .map(|k| k.as_deref().and_then(get).cloned().flatten())
                .collect(),
        ),
        (BinOp::JsonKeyExists, Value::Text(k)) => Value::Bool(has(k)),
        (BinOp::JsonKeysAll, ks) => Value::Bool(keys_of(ks)?.iter().all(|k| has(k))),
        (BinOp::JsonKeysAny, ks) => Value::Bool(keys_of(ks)?.iter().any(|k| has(k))),
        (BinOp::JsonContains, r) => match as_hstore(r) {
            Ok(small) => Value::Bool(contains(h, &small?)),
            Err(e) => return Some(Err(e)),
        },
        (BinOp::JsonContainedBy, r) => match as_hstore(r) {
            Ok(big) => Value::Bool(contains(&big?, h)),
            Err(e) => return Some(Err(e)),
        },
        (BinOp::Sub, r) => return Some(delete(h, r)),
        (BinOp::Concat, Value::Hstore(b)) => {
            let mut a = h.clone();
            a.retain(|(k, _)| !b.iter().any(|(bk, _)| bk == k));
            a.extend(b.iter().cloned());
            made(a)
        }
        _ => return None,
    }))
}

/// `h - x`: without the key `x`, the keys in the array `x`, or the pairs
/// of the hstore `x`.
fn delete(h: &[(String, Option<String>)], x: &Value<'_>) -> Result<Value<'static>, EvalError> {
    let mut out = h.to_vec();
    match x {
        Value::Null => return Ok(Value::Null),
        Value::Text(k) => out.retain(|(hk, _)| hk != k.as_ref()),
        Value::TextArray(_) => {
            let ks = keys_of(x).unwrap_or_default();
            out.retain(|(hk, _)| !ks.contains(hk));
        }
        Value::Hstore(pairs) => out.retain(|pair| !pairs.contains(pair)),
        other => {
            return Err(bad(alloc::format!(
                "cannot delete {other:?} from an hstore"
            )));
        }
    }
    Ok(Value::Hstore(out))
}

fn text_array(items: impl Iterator<Item = Option<String>>) -> Value<'static> {
    Value::TextArray(items.collect())
}

/// One of hstore's functions over `args`; `None` for a name it does not
/// have, or arguments it does not take.
pub(crate) fn call(name: &str, args: &[Value<'_>]) -> Option<Result<Value<'static>, EvalError>> {
    let hstore = |i: usize| match args.get(i) {
        Some(Value::Hstore(h)) => Some(h),
        _ => None,
    };
    let takes = match name {
        "akeys"
        | "avals"
        | "hstore_to_array"
        | "hstore_to_matrix"
        | "hstore_to_json"
        | "hstore_to_jsonb"
        | "hstore_to_json_loose"
        | "hstore_to_jsonb_loose" => 1,
        "hstore" => args.len().clamp(1, 2),
        _ => 2,
    };
    if args.len() != takes {
        return None;
    }
    if args.iter().any(Value::is_null) && !matches!(name, "hstore" | "tconvert") {
        return Some(Ok(Value::Null));
    }
    Some(Ok(match (name, args.len()) {
        ("akeys", 1) => text_array(hstore(0)?.iter().map(|(k, _)| Some(k.clone()))),
        ("avals", 1) => text_array(hstore(0)?.iter().map(|(_, v)| v.clone())),
        ("exist" | "isexists", 2) | ("defined" | "isdefined", 2) => {
            let Value::Text(k) = &args[1] else {
                return None;
            };
            let found = hstore(0)?.iter().find(|(hk, _)| hk == k.as_ref());
            Value::Bool(match name {
                "exist" | "isexists" => found.is_some(),
                _ => found.is_some_and(|(_, v)| v.is_some()),
            })
        }
        ("delete", 2) => return Some(delete(hstore(0)?, &args[1])),
        ("slice", 2) => {
            let ks = keys_of(&args[1])?;
            Value::Hstore(
                hstore(0)?
                    .iter()
                    .filter(|(k, _)| ks.contains(k))
                    .cloned()
                    .collect(),
            )
        }
        ("hstore_to_array", 1) => text_array(
            hstore(0)?
                .iter()
                .flat_map(|(k, v)| [Some(k.clone()), v.clone()]),
        ),
        ("hstore_to_matrix", 1) => Value::TextArray2D(
            hstore(0)?
                .iter()
                .map(|(k, v)| alloc::vec![Some(k.clone()), v.clone()])
                .collect(),
        ),
        ("hstore_to_json" | "hstore_to_jsonb", 1) => Value::json(to_json(hstore(0)?, false)),
        ("hstore_to_json_loose" | "hstore_to_jsonb_loose", 1) => {
            Value::json(to_json(hstore(0)?, true))
        }
        ("hstore" | "tconvert", 2) if !matches!(args[0], Value::TextArray(_)) => match &args[0] {
            Value::Null => Value::Null,
            k => {
                let v = match &args[1] {
                    Value::Null => None,
                    v => Some(text(v)?),
                };
                Value::Hstore(alloc::vec![(text(k)?, v)])
            }
        },
        ("hstore", 1) => return Some(from_array(&args[0])),
        ("hstore", 2) => return Some(from_arrays(&args[0], &args[1])),
        _ => return None,
    }))
}

fn text(v: &Value<'_>) -> Option<String> {
    match v {
        Value::Text(s) => Some(s.to_string()),
        _ => None,
    }
}

fn no_null_key() -> EvalError {
    bad("null value not allowed for hstore key")
}

/// `hstore(text[])`: alternating keys and values, or a two-column matrix.
fn from_array(a: &Value<'_>) -> Result<Value<'static>, EvalError> {
    let flat: Vec<Option<String>> = match a {
        Value::Null => return Ok(Value::Null),
        Value::TextArray(items) => items.clone(),
        Value::TextArray2D(rows) => {
            if rows.iter().any(|r| r.len() != 2) {
                return Err(bad("array must have two columns"));
            }
            rows.iter().flatten().cloned().collect()
        }
        _ => return Err(bad("array must be one- or two-dimensional")),
    };
    if flat.len() % 2 != 0 {
        return Err(bad("array must have even number of elements"));
    }
    let pairs = flat
        .chunks(2)
        .map(|kv| Ok((kv[0].clone().ok_or_else(no_null_key)?, kv[1].clone())))
        .collect::<Result<Pairs, EvalError>>()?;
    Ok(made(pairs))
}

/// `hstore(keys, values)`.
fn from_arrays(k: &Value<'_>, v: &Value<'_>) -> Result<Value<'static>, EvalError> {
    let Value::TextArray(keys) = k else {
        return Ok(Value::Null);
    };
    let values: Vec<Option<String>> = match v {
        Value::Null => alloc::vec![None; keys.len()],
        Value::TextArray(values) if values.len() == keys.len() => values.clone(),
        _ => return Err(bad("arrays must have same bounds")),
    };
    let pairs = keys
        .iter()
        .zip(values)
        .map(|(k, v)| Ok((k.clone().ok_or_else(no_null_key)?, v)))
        .collect::<Result<Pairs, EvalError>>()?;
    Ok(made(pairs))
}

/// An hstore as a JSON object, its values strings; `loose` reads `t`, `f`
/// and a JSON number as themselves.
fn to_json(h: &[(String, Option<String>)], loose: bool) -> String {
    let quoted = |s: &str| crate::json::JsonValue::String(s.to_string()).to_json_text();
    let value = |v: &Option<String>| match v {
        None => String::from("null"),
        Some(s) if loose && s == "t" => String::from("true"),
        Some(s) if loose && s == "f" => String::from("false"),
        Some(s) if loose && is_json_number(s) => s.clone(),
        Some(s) => quoted(s),
    };
    let body: Vec<String> = h
        .iter()
        .map(|(k, v)| alloc::format!("{}: {}", quoted(k), value(v)))
        .collect();
    alloc::format!("{{{}}}", body.join(", "))
}

/// JSON's number grammar: no leading zero, an optional fraction and
/// exponent.
fn is_json_number(s: &str) -> bool {
    let b = s.strip_prefix('-').unwrap_or(s).as_bytes();
    let digits = |b: &[u8]| b.iter().take_while(|c| c.is_ascii_digit()).count();
    let int = digits(b);
    if int == 0 || (int > 1 && b[0] == b'0') {
        return false;
    }
    let mut rest = &b[int..];
    if let Some(f) = rest.strip_prefix(b".") {
        let n = digits(f);
        if n == 0 {
            return false;
        }
        rest = &f[n..];
    }
    if let Some(e) = rest.strip_prefix(b"e").or_else(|| rest.strip_prefix(b"E")) {
        let e = e
            .strip_prefix(b"+")
            .or_else(|| e.strip_prefix(b"-"))
            .unwrap_or(e);
        let n = digits(e);
        if n == 0 {
            return false;
        }
        rest = &e[n..];
    }
    rest.is_empty()
}
