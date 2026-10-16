//! The `each` functions as a table of `key text` and `value`: text for
//! hstore's `each` and the `_text` forms, json or jsonb for the others.

use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Row, Value};

use crate::eval::EvalError;

/// The value column's type when `name` is one of the `each` functions.
pub(crate) fn value_type(name: &str) -> Option<DataType> {
    match name {
        "jsonb_each" => Some(DataType::Jsonb),
        "json_each" => Some(DataType::Json),
        "jsonb_each_text" | "json_each_text" | "each" => Some(DataType::Text),
        _ => None,
    }
}

pub(crate) fn columns(value: DataType) -> Vec<ColumnSchema> {
    alloc::vec![
        ColumnSchema::new("key", DataType::Text, false),
        ColumnSchema::new("value", value, value == DataType::Text),
    ]
}

pub(crate) fn rows(
    arg: &Value,
    name: &str,
    value: DataType,
) -> Result<Vec<Row<'static>>, EvalError> {
    let as_text = value == DataType::Text;
    let pairs = crate::json::each_rows(arg, as_text, name)?;
    Ok(pairs
        .into_iter()
        .map(|(k, v)| {
            let value = match v {
                Some(s) if as_text => Value::text(s),
                Some(s) => Value::json(s),
                None => Value::Null,
            };
            Row::new(alloc::vec![Value::text(k), value])
        })
        .collect())
}
