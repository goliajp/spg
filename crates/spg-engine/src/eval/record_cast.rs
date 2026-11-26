//! A cast to `record` or `record[]`, which keeps a row or an array of rows
//! as it is and reads no text: PostgreSQL 18.6 cannot input an anonymous
//! composite, though an empty array needs no row read.

use spg_storage::Value;

use super::EvalError;

/// Whether `name` is `record` (`Some(false)`) or `record[]`, which the
/// parser names `record_array` (`Some(true)`).
pub(super) fn of_record(name: &str) -> Option<bool> {
    if name.eq_ignore_ascii_case("record") {
        Some(false)
    } else if name.eq_ignore_ascii_case("record_array") {
        Some(true)
    } else {
        None
    }
}

/// `v` cast to `record`, or to `record[]` when `array`.
pub(super) fn cast(v: Value<'static>, array: bool) -> Result<Value<'static>, EvalError> {
    match (v, array) {
        (v @ (Value::Composite(_) | Value::Null), false) => Ok(v),
        (v @ (Value::RecordArray(_) | Value::Null), true) => Ok(v),
        (Value::Text(t), true) if t.trim() == "{}" => {
            Ok(Value::RecordArray(alloc::vec::Vec::new()))
        }
        (Value::Text(_), true) => Err(EvalError::TypeMismatch {
            detail: "input of anonymous composite types is not implemented".into(),
        }),
        // an array of no rows needs none read; another is refused by its elements' type
        (other, true) if let Some(items) = crate::eval::values::array_elements(&other) => {
            match items.into_iter().next() {
                None => Ok(Value::RecordArray(alloc::vec::Vec::new())),
                Some(first) => Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "cannot cast type {} to record",
                        crate::eval::strings::pg_typeof_name(&first)
                    ),
                }),
            }
        }
        (other, _) => Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "cannot cast type {} to record{}",
                crate::eval::strings::pg_typeof_name(&other),
                if array { "[]" } else { "" }
            ),
        }),
    }
}
