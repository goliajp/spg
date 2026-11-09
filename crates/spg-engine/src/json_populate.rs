//! A JSON value as the text of an array, the way PostgreSQL 18.6 fills an
//! array column of `json_to_record` and its family: a JSON array becomes
//! `{…}` element by element (nested arrays as further dimensions when every
//! element is one), a string is read as array text itself, and null stays
//! NULL. `jsonb_to_record('{"c":[1,2]}') AS t(c int[])` is `{1,2}`.

use alloc::string::String;

use spg_storage::Value;

use crate::eval::EvalError;
use crate::json::JsonValue;

/// `__json_array_text(j)`: the array text `j` fills an array column with.
pub(crate) fn call(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let [arg] = args else {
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
    Ok(match j {
        JsonValue::Null => Value::Null,
        JsonValue::String(s) => Value::text(s),
        j => Value::text(array_text(&j)),
    })
}

fn array_text(j: &JsonValue) -> String {
    let JsonValue::Array(items) = j else {
        return quoted(&j.to_json_text());
    };
    let nested = !items.is_empty() && items.iter().all(|e| matches!(e, JsonValue::Array(_)));
    let parts: alloc::vec::Vec<String> = items
        .iter()
        .map(|e| match e {
            JsonValue::Null => String::from("NULL"),
            JsonValue::String(s) => quoted(s),
            JsonValue::Array(_) if nested => array_text(e),
            JsonValue::Array(_) | JsonValue::Object(_) => quoted(&e.to_json_text()),
            e => e.to_json_text(),
        })
        .collect();
    alloc::format!("{{{}}}", parts.join(","))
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
