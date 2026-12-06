//! Preserve an array's shape while assigning its elements to a column.

use spg_storage::{DataType, ShapedArray, Value};

use crate::EngineError;
use crate::conversions::coerce_value;

pub(crate) fn coerce(
    v: Value<'static>,
    expected: DataType,
    col_name: &str,
    position: usize,
) -> Result<Result<Value<'static>, EngineError>, Value<'static>> {
    if !spg_storage::shapeable(expected) {
        return Err(v);
    }
    if let Value::Text(s) = &v {
        return super::coerce_text(s, expected, col_name, position).ok_or(v);
    }
    let (dims, items) = match v {
        Value::Shaped(a) => {
            let ShapedArray { dims, items } = *a;
            (dims, items)
        }
        v if let Some((rows, cols)) = crate::eval::values::array_2d_dims(&v)
            && let Some(items) = crate::eval::values::flatten_2d(&v) =>
        {
            (alloc::vec![(1, rows as u32), (1, cols as u32)], items)
        }
        v => return Err(v),
    };
    Ok(coerce_value(items, expected, col_name, position).map(|items| Value::shaped(dims, items)))
}
