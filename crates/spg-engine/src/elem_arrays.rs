//! Values of the arrays kept as element text (`cidr[]`, `macaddr[]`,
//! `macaddr8[]`, `bit[]`, `bit varying[]`): each element read and written
//! by its own type.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ArrayElem, DataType, Value};

use crate::EngineError;
use crate::conversions::coerce_value;

/// The type an element is read back as: a bit string of any length.
fn element_type(e: ArrayElem) -> DataType {
    match e {
        ArrayElem::Bit | ArrayElem::Varbit => DataType::BitVarying(0),
        other => other.scalar(),
    }
}

/// An element, stored as its type's text, as a value of that type.
pub(crate) fn element(e: ArrayElem, text: &str) -> Value<'static> {
    coerce_value(Value::text(text), element_type(e), "", 0)
        .expect("an element was its type's text when it was written")
}

/// `items` as an array of `e`, each element read by its type (refused as
/// that type refuses it) and kept as its output text.
pub(crate) fn from_items(
    e: ArrayElem,
    items: Vec<Option<String>>,
) -> Result<Value<'static>, EngineError> {
    let ty = element_type(e);
    let canonical = |s: String| -> Result<String, EngineError> {
        Ok(crate::eval::value_to_text(&coerce_value(
            Value::text(s),
            ty,
            "",
            0,
        )?))
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(match item {
            Some(s) => Some(canonical(s)?),
            None => None,
        });
    }
    Ok(Value::ElemArray(e, out))
}

/// Each element of a bit array as a `bit(n)` (`varying`: at most `n`),
/// assigned (refused when it does not fit) or cast (cut or padded); each of
/// a vector array as a vector of `n` dimensions, refused when it has others.
pub(crate) fn bits_of_length(
    v: Value<'static>,
    n: u32,
    cast: bool,
) -> Result<Value<'static>, EngineError> {
    if let Value::ElemArray(e @ (ArrayElem::Vector | ArrayElem::Halfvec), items) = &v {
        let DataType::Vector { encoding, .. } = e.scalar() else {
            return Ok(v);
        };
        let ty = DataType::Vector { dim: n, encoding };
        for s in items.iter().flatten() {
            coerce_value(element(*e, s), ty, "", 0)?;
        }
        return Ok(v);
    }
    let Value::ElemArray(e @ (ArrayElem::Bit | ArrayElem::Varbit), items) = v else {
        return Ok(v);
    };
    let name = if e == ArrayElem::Bit { "bit" } else { "varbit" };
    let target = spg_sql::ast::CastTarget::Named(alloc::format!("{name}({n})"));
    let ty = if e == ArrayElem::Bit {
        DataType::Bit(n)
    } else {
        DataType::BitVarying(n)
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(match item {
            Some(s) => {
                let bits = element(e, &s);
                let sized = if cast {
                    crate::eval::cast::cast_value(bits, target.clone())
                        .map_err(EngineError::Eval)?
                } else {
                    coerce_value(bits, ty, "", 0)?
                };
                Some(crate::eval::value_to_text(&sized))
            }
            None => None,
        });
    }
    Ok(Value::ElemArray(e, out))
}

/// An aggregate's array as the type its argument gives it, which the value
/// cannot carry: a timestamptz array holds timestamps, a `name[]` text.
pub(crate) fn as_static_type(v: Value<'static>, ty: Option<DataType>) -> Value<'static> {
    match (v, ty) {
        (Value::TimestampArray(items), Some(DataType::TimestamptzArray)) => {
            Value::TimestamptzArray(items)
        }
        (Value::TextArray(items), Some(DataType::ElemArray(e))) => {
            let texts = items.iter().map(|x| x.as_ref().map(|s| String::from(&**s)));
            from_items(e, texts.collect()).unwrap_or(Value::TextArray(items))
        }
        // the elements a text array holds as the type they were
        (Value::TextArray(items), Some(DataType::VarcharArray)) => Value::VarcharArray(items),
        (Value::TextArray(items), Some(DataType::JsonArray)) => Value::JsonArray(items),
        (Value::TextArray(items), Some(DataType::JsonbArray)) => Value::JsonbArray(items),
        // NULLs alone fell to text for want of a value to type them: read back
        // from the text form, the way a stored `'{NULL}'` is
        (Value::TextArray(items), Some(ty))
            if ty != DataType::TextArray
                && crate::conversions::array_element_type(ty).is_some()
                && items.iter().all(Option::is_none) =>
        {
            let v = Value::TextArray(items);
            let text = Value::text(crate::eval::value_to_text(&v));
            coerce_value(text, ty, "", 0).unwrap_or(v)
        }
        (v, _) => v,
    }
}
