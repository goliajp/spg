//! `SET arr[i] = v`, lowered to `arr = __array_assign(arr, i, v)`, as
//! PostgreSQL 18.6 assigns an element of a one-dimensional array of any
//! element type: within the bounds it replaces the element, past either
//! end it pads with NULLs and moves that bound (`[0:4]={7,9,NULL,5,6}`),
//! and a NULL or empty array becomes the one element at that subscript
//! (`[3:3]={5}`).

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

use crate::eval::EvalError;

pub(super) fn assign(args: &[Value<'_>]) -> Result<Value<'static>, EvalError> {
    let [base, index, value] = args else {
        return Err(EvalError::WrongArity {
            name: String::from("__array_assign"),
            types: String::new(),
        });
    };
    let idx = match index {
        Value::SmallInt(n) => i64::from(*n),
        Value::Int(n) => i64::from(*n),
        Value::BigInt(n) => *n,
        Value::Null => {
            return Err(EvalError::TypeMismatch {
                detail: "array subscript in assignment must not be null".into(),
            });
        }
        other => {
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!(
                    "array subscript must be integer, got {}",
                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                ),
            });
        }
    };
    if let Some(records) = record_element(base, idx, value) {
        return Ok(records);
    }
    // an earlier assignment's array text (an array of a composite type)
    let pending = matches!(base, Value::Text(_));
    let parsed;
    let base = if let Value::Text(t) = base {
        parsed = crate::conversions::coerce_value(
            Value::text(String::from(t.as_ref())),
            spg_storage::DataType::TextArray,
            "",
            0,
        )
        .map_err(|e| EvalError::TypeMismatch {
            detail: crate::sqlstate::error_to_wire(&e).1,
        })?;
        &parsed
    } else {
        base
    };
    // the elements as text, a NULL as none, from the lower bound
    let (lower, mut items): (i64, Vec<Option<String>>) = match base {
        Value::Null => (idx, Vec::new()),
        Value::Shaped(a) if a.dims.len() != 1 => return Err(not_one_dimension(base)),
        Value::Shaped(a) => (
            i64::from(a.dims[0].0),
            texts(&a.items).ok_or_else(|| not_one_dimension(base))?,
        ),
        other => (1, texts(other).ok_or_else(|| not_one_dimension(base))?),
    };
    let lower = if items.is_empty() { idx } else { lower };
    let element = (!value.is_null()).then(|| crate::eval::value_to_text(value));
    if idx < lower {
        let pad = usize::try_from(lower - idx).unwrap_or(usize::MAX);
        items.splice(0..0, core::iter::repeat_n(None, pad));
    }
    let lower = lower.min(idx);
    let at = usize::try_from(idx - lower).unwrap_or(usize::MAX);
    if at >= items.len() {
        items.resize(at + 1, None);
    }
    items[at] = element;
    let upper = lower + i64::try_from(items.len()).unwrap_or(i64::MAX) - 1;
    let mut literal = if lower == 1 {
        String::new()
    } else {
        alloc::format!("[{lower}:{upper}]=")
    };
    literal.push('{');
    for (i, e) in items.iter().enumerate() {
        if i > 0 {
            literal.push(',');
        }
        match e {
            None => literal.push_str("NULL"),
            Some(t) => literal.push_str(&quoted(t)),
        }
    }
    literal.push('}');
    // a NULL array takes the element's array type; with neither typed the
    // column's, which the write converts the text to
    let ty = base.data_type().or_else(|| {
        value
            .data_type()
            .and_then(crate::user_type_arrays::array_of)
    });
    let Some(ty) = ty.filter(|_| !pending) else {
        return Ok(Value::text(literal));
    };
    crate::conversions::coerce_value(Value::text(literal), ty, "", 0).map_err(|e| {
        EvalError::TypeMismatch {
            detail: crate::sqlstate::error_to_wire(&e).1,
        }
    })
}

/// An array of records with a record put at `idx` from its lower bound of
/// 1, the records kept as they are rather than as their text, which an
/// array of a row type would read as records to fit again.
fn record_element(base: &Value<'_>, idx: i64, value: &Value<'_>) -> Option<Value<'static>> {
    let mut items = match base {
        Value::RecordArray(items) => items.clone(),
        Value::Null if matches!(value, Value::Composite(_)) => Vec::new(),
        _ => return None,
    };
    let at = usize::try_from(idx.checked_sub(1)?).ok()?;
    if !matches!(value, Value::Composite(_) | Value::Null) || (items.is_empty() && at > 0) {
        return None;
    }
    if at >= items.len() {
        items.resize(at + 1, Value::Null);
    }
    items[at] = value.clone().into_owned();
    Some(Value::RecordArray(items))
}

/// The elements of a one-dimensional array as text, a NULL as none.
fn texts(v: &Value<'_>) -> Option<Vec<Option<String>>> {
    let n = crate::eval::values::array_len(v)?;
    (0..n)
        .map(|i| {
            let e = crate::eval::values::array_element_at(v, i)?;
            Some((!e.is_null()).then(|| crate::eval::value_to_text(&e)))
        })
        .collect()
}

/// An element as an array literal writes it: quoted when it is empty, says
/// NULL, or holds a character the literal's syntax uses.
fn quoted(t: &str) -> String {
    let plain = !t.is_empty()
        && !t.eq_ignore_ascii_case("null")
        && !t
            .chars()
            .any(|c| matches!(c, '{' | '}' | ',' | '"' | '\\') || c.is_whitespace());
    if plain {
        return String::from(t);
    }
    let mut out = String::from("\"");
    for c in t.chars() {
        if matches!(c, '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn not_one_dimension(base: &Value<'_>) -> EvalError {
    EvalError::TypeMismatch {
        detail: alloc::format!(
            "array element assignment target must be an array, got {}",
            crate::conversions::pg_type_name_for_error_opt(base.data_type())
        ),
    }
}
