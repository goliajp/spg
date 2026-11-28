//! A JSON value as the text of an array, the way PostgreSQL 18.6 fills an
//! array from JSON (`json_to_record`, `json_populate_record`, a stored
//! composite's array field): a JSON array becomes `{…}` element by element,
//! a string is read as array text itself, and null stays NULL.
//!
//! The first element, and its first element in turn, fixes how many
//! dimensions there are; below that every element must be an array of the
//! same length as its siblings, and at the last one an array or object is
//! an element's text. `jsonb_to_record('{"c":[1,2]}') AS t(c int[])` is `{1,2}`.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use spg_storage::Value;

use crate::eval::EvalError;
use crate::json::JsonValue;

/// `__json_array_text(j, key)`: the array text `j`, the value of `key`, fills an array column with.
pub(crate) fn call(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let [arg, key] = args else {
        return Err(EvalError::WrongArity {
            name: String::from("__json_array_text"),
            types: crate::eval::functions::arg_type_list(args),
        });
    };
    let Value::Json(src) = arg else {
        return Ok(Value::Null);
    };
    let j = crate::json::parse(src).map_err(|e| EvalError::TypeMismatch {
        detail: alloc::format!("invalid input syntax for type json: {e}"),
    })?;
    let key = crate::eval::value_to_text(key);
    filled(&j, &key)
}

/// The array value `j` gives the key `key`: its text, or NULL.
pub(crate) fn filled(j: &JsonValue, key: &str) -> Result<Value<'static>, EvalError> {
    Ok(match j {
        JsonValue::Null => Value::Null,
        JsonValue::String(s) => Value::text(s.clone()),
        j => Value::text(array_text(j, key)?),
    })
}

/// The field `name` of type `ty` that the JSON object `doc` fills, `None`
/// when `doc` has no such key: an array field from a JSON array, any other
/// from the key's text.
pub(crate) fn field(
    doc: &Value<'_>,
    name: &str,
    ty: spg_storage::DataType,
) -> Result<Option<Value<'static>>, EvalError> {
    let key = Value::text(String::from(name));
    let array = crate::conversions::array_element_type(ty).is_some();
    let raw = match crate::json::path_get(doc, &key, !array)? {
        Value::Json(src) if array => {
            let j = crate::json::parse(&src).map_err(|e| EvalError::TypeMismatch {
                detail: alloc::format!("invalid input syntax for type json: {e}"),
            })?;
            filled(&j, name)?
        }
        raw => raw,
    };
    if matches!(raw, Value::Null) {
        return Ok(None);
    }
    let v = crate::conversions::coerce_value(raw, ty, "", 0);
    v.map(Some).map_err(crate::range_user::eval_error)
}

/// The array text of `j`, a JSON array.
fn array_text(j: &JsonValue, key: &str) -> Result<String, EvalError> {
    let JsonValue::Array(_) = j else {
        return Err(expected(alloc::format!("value of key \"{key}\"")));
    };
    let mut ndims = 0;
    let mut first = j;
    while let JsonValue::Array(items) = first {
        ndims += 1;
        match items.first() {
            Some(e) => first = e,
            None => break,
        }
    }
    let mut lengths = alloc::vec![None; ndims];
    let mut out = String::new();
    write(j, key, &mut Vec::new(), &mut lengths, &mut out)?;
    if lengths.contains(&Some(0)) {
        return Ok(String::from("{}"));
    }
    Ok(out)
}

/// `j`, an array `path.len()` deep, onto `out`, its length held to its siblings'.
fn write(
    j: &JsonValue,
    key: &str,
    path: &mut Vec<usize>,
    lengths: &mut [Option<usize>],
    out: &mut String,
) -> Result<(), EvalError> {
    let JsonValue::Array(items) = j else {
        let at = path.iter().fold(String::new(), |mut at, i| {
            let _ = write!(at, "[{i}]");
            at
        });
        return Err(expected(alloc::format!(
            "array element {at} of key \"{key}\""
        )));
    };
    let depth = path.len();
    match lengths[depth] {
        Some(n) if n != items.len() => {
            return Err(EvalError::Raised {
                sqlstate: "22P02".into(),
                message: String::from(
                    "malformed JSON array\nDETAIL:  Multidimensional arrays must have \
                     sub-arrays with matching dimensions.",
                ),
            });
        }
        _ => lengths[depth] = Some(items.len()),
    }
    out.push('{');
    for (i, e) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if depth + 1 < lengths.len() {
            path.push(i);
            write(e, key, path, lengths, out)?;
            path.pop();
            continue;
        }
        match e {
            JsonValue::Null => out.push_str("NULL"),
            JsonValue::String(s) => out.push_str(&quoted(s)),
            JsonValue::Array(_) | JsonValue::Object(_) => out.push_str(&quoted(&e.to_json_text())),
            e => out.push_str(&e.to_json_text()),
        }
    }
    out.push('}');
    Ok(())
}

fn expected(what: String) -> EvalError {
    EvalError::Raised {
        sqlstate: "22P02".into(),
        message: alloc::format!("expected JSON array\nHINT:  See the {what}."),
    }
}

/// An element in double quotes, `"` and `\` escaped.
fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        if matches!(c, '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}
