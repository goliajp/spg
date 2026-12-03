//! The element length of a `char(n)[]` / `varchar(n)[]`: each element of a
//! value assigned to such a column is one of `char(n)` / `varchar(n)`
//! (blank-padded, or refused when too long), and an explicit cast to one
//! cuts each element to `n` instead of refusing it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Value};

use crate::EngineError;

/// `v` as a value of `col`, each element assigned to the column's element
/// type; unchanged for a column that declares no element length.
pub(crate) fn conform(
    col: &ColumnSchema,
    v: Value<'static>,
) -> Result<Value<'static>, EngineError> {
    match col.elem_len {
        Some(n) => assign(col.ty, n, &col.name, v),
        None => Ok(v),
    }
}

/// `v` assigned to a column `name` of type `ty` whose elements are `n` long.
pub(crate) fn assign(
    ty: DataType,
    n: u32,
    name: &str,
    v: Value<'static>,
) -> Result<Value<'static>, EngineError> {
    let elem = match ty {
        DataType::CharArray => DataType::Char(n),
        DataType::VarcharArray => DataType::Varchar(n),
        DataType::ElemArray(_) => return crate::elem_arrays::bits_of_length(v, n, false),
        _ => return Ok(v),
    };
    map_elements(v, |s| {
        let one = crate::conversions::coerce_value(Value::text(s), elem, name, 0)?;
        Ok(crate::eval::value_to_text(&one))
    })
}

/// `v::char(n)[]` (`pad`) or `v::varchar(n)[]`: each element cut to `n`
/// characters, and a `char` one blank-padded to it.
pub(crate) fn cast(v: Value<'static>, n: u32, pad: bool) -> Value<'static> {
    let n = n as usize;
    map_elements(v, |s| {
        let mut cut: String = s.chars().take(n).collect();
        if pad {
            let short = n - cut.chars().count();
            cut.extend(core::iter::repeat_n(' ', short));
        }
        Ok::<_, EngineError>(cut)
    })
    .expect("cutting an element cannot fail")
}

fn map_elements<E>(
    v: Value<'static>,
    mut f: impl FnMut(&str) -> Result<String, E>,
) -> Result<Value<'static>, E> {
    if let Value::Shaped(mut a) = v {
        a.items = map_elements(a.items, f)?;
        return Ok(Value::Shaped(a));
    }
    let mut each = |items: Vec<Option<String>>| -> Result<Vec<Option<String>>, E> {
        items
            .into_iter()
            .map(|e| e.map(|s| f(&s)).transpose())
            .collect()
    };
    Ok(match v {
        Value::CharArray(items) => Value::CharArray(each(items)?),
        Value::VarcharArray(items) => Value::VarcharArray(each(items)?),
        Value::TextArray(items) => Value::TextArray(each(items)?),
        Value::TextArray2D(rows) => {
            Value::TextArray2D(rows.into_iter().map(each).collect::<Result<_, E>>()?)
        }
        other => other,
    })
}
