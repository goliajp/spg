//! `array_agg` over arrays: PostgreSQL stacks them into one more
//! dimension.

use alloc::format;
use alloc::vec::Vec;

use spg_storage::Value;

use crate::eval::EvalError;

/// Can `array_agg` take `v` beside `items`? Arrays stack into one more
/// dimension, so they must all be there, be non-empty and agree in length;
/// PostgreSQL 18.6's refusals, word for word.
pub(crate) fn stackable(items: &[Value<'static>], v: &Value<'_>) -> Result<(), EvalError> {
    let len = crate::eval::values::array_len;
    let refuse = |what: &str| {
        Err(EvalError::TypeMismatch {
            detail: format!("cannot accumulate {what}"),
        })
    };
    match (len(v), items.first()) {
        (Some(0), _) => refuse("empty arrays"),
        (Some(_), _) if items.iter().any(|i| matches!(i, Value::Null)) => refuse("null arrays"),
        (Some(n), Some(first)) if len(first) != Some(n) => {
            refuse("arrays of different dimensionality")
        }
        (None, _) if matches!(v, Value::Null) && items.iter().any(|i| len(i).is_some()) => {
            refuse("null arrays")
        }
        _ => Ok(()),
    }
}

/// `array_agg` of an array-typed argument refuses a NULL even where no
/// array came before it, which the values alone cannot show.
pub(crate) fn null_refused(
    name: &str,
    arg_is_array: bool,
    items: &[Value<'static>],
) -> Result<(), EvalError> {
    if name == "array_agg" && arg_is_array && items.iter().any(|i| matches!(i, Value::Null)) {
        return Err(EvalError::TypeMismatch {
            detail: "cannot accumulate null arrays".into(),
        });
    }
    Ok(())
}

/// Whether an `array_agg` declared `declared` stacks arrays.
pub(crate) fn stacks(declared: Option<spg_storage::DataType>) -> bool {
    use spg_storage::DataType as D;
    matches!(
        declared,
        Some(D::IntArray2D | D::BigIntArray2D | D::BoolArray2D | D::TextArray2D)
    )
}

/// `array_agg` over arrays: one more dimension, of the inputs' own element
/// type where SPG has a two-dimensional form of it and of their text
/// otherwise. `None` when the inputs are not all arrays.
pub(crate) fn stacked(items: &[Value<'static>]) -> Option<Value<'static>> {
    macro_rules! rows {
        ($variant:ident) => {
            items
                .iter()
                .map(|i| match i {
                    Value::$variant(r) => Some(r.clone()),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()
        };
    }
    if !items
        .iter()
        .all(|i| crate::eval::values::array_len(i).is_some())
    {
        return None;
    }
    if let Some(r) = rows!(IntArray) {
        return Some(Value::IntArray2D(r));
    }
    if let Some(r) = rows!(BigIntArray) {
        return Some(Value::BigIntArray2D(r));
    }
    if let Some(r) = rows!(BoolArray) {
        return Some(Value::BoolArray2D(r));
    }
    if let Some(r) = rows!(TextArray) {
        return Some(Value::TextArray2D(r));
    }
    let style = crate::eval::RenderStyle::default();
    let text = |e: Value<'static>| match e {
        Value::Null => None,
        e => Some(crate::eval::values::value_to_text_styled(&e, &style)),
    };
    let rows = items
        .iter()
        .map(|i| {
            crate::eval::values::array_elements(i).map(|es| es.into_iter().map(text).collect())
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Value::TextArray2D(rows))
}
