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

/// hstore's `each` exists once the extension is installed and takes an
/// hstore (or a NULL, which is one); anything else names no function, as
/// PostgreSQL says, an untyped literal or NULL naming its type `unknown`.
pub(crate) fn refuse_unless_hstore(
    arg: &spg_sql::ast::Expr,
    value: &Value,
    cat: &spg_storage::Catalog,
) -> Result<(), EvalError> {
    use spg_sql::ast::{Expr, Literal};
    let installed = cat.extensions().contains_key("hstore");
    if installed && matches!(value, Value::Hstore(_) | Value::Null) {
        return Ok(());
    }
    let ty = match arg {
        Expr::Literal(Literal::String(_) | Literal::Null) => alloc::string::String::from("unknown"),
        _ => crate::conversions::pg_type_name_for_error_opt(value.data_type()),
    };
    Err(EvalError::TypeMismatch {
        detail: alloc::format!(
            "function each({ty}) does not exist{}",
            crate::eval::NO_FUNCTION_HINT
        ),
    })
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
    mysql: bool,
) -> Result<Vec<Row<'static>>, EvalError> {
    let as_text = value == DataType::Text;
    let pairs = crate::json::each_rows_in(arg, as_text, name, mysql)?;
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
