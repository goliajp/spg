//! `ts_filter(tsvector, "char"[])` and `array_to_tsvector(text[])`, as
//! PostgreSQL 18.6 has them: a string literal is read as the parameter's
//! type, and an array element refused with PostgreSQL's SQLSTATE.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ArrayElem, DataType, TsLexeme, Value};

use crate::eval::EvalError;

fn raised(sqlstate: &'static str, message: String) -> EvalError {
    EvalError::Raised {
        sqlstate: sqlstate.into(),
        message,
    }
}

/// Arguments of types `name` has no form for, in the evaluator's own
/// sentence, which the caller turns into PG's "function … does not exist".
fn mismatch(name: &str, args: &[&Value<'_>]) -> EvalError {
    let types: Vec<_> = (args.iter())
        .map(|v| crate::conversions::pg_type_name_for_error_opt(v.data_type()))
        .collect();
    EvalError::TypeMismatch {
        detail: alloc::format!("{name}() has no such form, got {}", types.join(", ")),
    }
}

/// `v` read as `ty`, as its input function reads text.
fn as_type(v: &Value<'_>, ty: DataType) -> Result<Value<'static>, EvalError> {
    match v {
        Value::Text(_) => crate::conversions::coerce_value(v.clone().into_owned(), ty, "", 0)
            .map_err(|e| EvalError::TypeMismatch {
                detail: alloc::format!("{e}"),
            }),
        _ => Ok(v.clone().into_owned()),
    }
}

/// The weight a `"char"` names, of either case.
fn weight(c: &str) -> Result<u8, EvalError> {
    let Value::Char1(b) = as_type(&Value::text(String::from(c)), DataType::Char1)? else {
        return Err(raised(
            "22023",
            alloc::format!("unrecognized weight: \"{c}\""),
        ));
    };
    match b.to_ascii_uppercase() {
        w @ b'A'..=b'D' => Ok(b'D' - w),
        _ if (b' '..0x7f).contains(&b) => Err(raised(
            "22023",
            alloc::format!("unrecognized weight: \"{}\"", char::from(b)),
        )),
        _ => Err(raised(
            "22023",
            alloc::format!("unrecognized weight: \"\\{b:03o}\""),
        )),
    }
}

/// `ts_filter(v, weights)`: each lexeme's positions of those weights, and
/// only the lexemes left with one.
pub(crate) fn ts_filter(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let [v, weights] = args else {
        return Err(crate::eval::functions::wrong_arity("ts_filter", args));
    };
    let (lexemes, items) = match (v, weights) {
        (Value::Null, _) | (_, Value::Null) => return Ok(Value::Null),
        (Value::TsVector(l), Value::ElemArray(ArrayElem::Char, i)) => (l, i),
        _ => return Err(mismatch("ts_filter", &[v, weights])),
    };
    let mut mask = 0u8;
    for item in items {
        let Some(c) = item else {
            return Err(raised("22004", "weight array may not contain nulls".into()));
        };
        mask |= 1 << weight(c)?;
    }
    let kept = lexemes.iter().filter_map(|l| {
        let positions: Vec<_> = (l.positions.iter())
            .filter(|p| mask & (1 << p.weight) != 0)
            .copied()
            .collect();
        (!positions.is_empty()).then(|| TsLexeme {
            word: l.word.clone(),
            positions,
        })
    });
    Ok(Value::TsVector(kept.collect()))
}

/// `ts_delete(v, word)` and `ts_delete(v, words)`: `v` without those
/// lexemes; a NULL among the words names none.
pub(crate) fn ts_delete(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let [v, words] = args else {
        return Err(crate::eval::functions::wrong_arity("ts_delete", args));
    };
    let (lexemes, gone): (_, Vec<&str>) = match (v, words) {
        (Value::Null, _) | (_, Value::Null) => return Ok(Value::Null),
        (Value::TsVector(l), Value::Text(w)) => (l, alloc::vec![w.as_ref()]),
        (Value::TsVector(l), Value::TextArray(ws)) => {
            (l, ws.iter().flatten().map(String::as_str).collect())
        }
        _ => return Err(mismatch("ts_delete", &[v, words])),
    };
    let kept = lexemes.iter().filter(|l| !gone.contains(&l.word.as_str()));
    Ok(Value::TsVector(kept.cloned().collect()))
}

/// `array_to_tsvector(words)`: each word once, sorted, without positions.
pub(crate) fn array_to_tsvector(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let [words] = args else {
        return Err(crate::eval::functions::wrong_arity(
            "array_to_tsvector",
            args,
        ));
    };
    let items = match words {
        Value::Null => return Ok(Value::Null),
        Value::TextArray(items) => items,
        other => return Err(mismatch("array_to_tsvector", &[other])),
    };
    let mut words = Vec::with_capacity(items.len());
    for item in items {
        match item {
            None => {
                return Err(raised("22004", "lexeme array may not contain nulls".into()));
            }
            Some(w) if w.is_empty() => {
                return Err(raised(
                    "2200F",
                    "lexeme array may not contain empty strings".into(),
                ));
            }
            Some(w) => words.push(w),
        }
    }
    words.sort();
    words.dedup();
    let lexemes = words.into_iter().map(|word| TsLexeme {
        word: word.clone(),
        positions: Vec::new(),
    });
    Ok(Value::TsVector(lexemes.collect()))
}
