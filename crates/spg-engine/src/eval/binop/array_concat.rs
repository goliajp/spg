//! `||` on the array types without an arm of their own: two arrays
//! concatenate and an element is appended or prepended, the elements first
//! brought to the type both sides share (`integer[] || numeric[]` is a
//! `numeric[]`).

use spg_storage::{DataType, Value};

use super::super::values::{array_elements, array_len, array_rebuild};
use crate::eval::EvalError;

/// An array of rows beside a string literal, which PostgreSQL reads as an
/// array of the same rows (`'x'` is a malformed array literal).
pub(crate) fn rows_beside_literal(
    (lhs, l): (&spg_sql::ast::Expr, &Value<'static>),
    (rhs, r): (&spg_sql::ast::Expr, &Value<'static>),
) -> Option<Result<Value<'static>, EvalError>> {
    use spg_sql::ast::{Expr, Literal};
    let literal = |e: &Expr| matches!(e, Expr::Literal(Literal::String(_)));
    let read = |items: &[Value<'static>], v: &Value<'static>| {
        crate::record_array::of_text(&crate::eval::value_to_text(v), items)
    };
    let joined = |a: Value<'static>, b: Value<'static>| {
        concat(&a, &b).ok_or_else(|| EvalError::TypeMismatch {
            detail: "operator does not exist: record[] || record[]".into(),
        })
    };
    match (l, r) {
        (Value::RecordArray(items), v) if literal(rhs) && !v.is_null() => {
            Some(read(items, v).and_then(|b| joined(l.clone(), b)))
        }
        (v, Value::RecordArray(items)) if literal(lhs) && !v.is_null() => {
            Some(read(items, v).and_then(|a| joined(a, r.clone())))
        }
        _ => None,
    }
}

/// The concatenation, or `None` when `l` and `r` are not two arrays or an
/// array and a value whose types share one.
pub(crate) fn concat(l: &Value<'static>, r: &Value<'static>) -> Option<Value<'static>> {
    if let Some(v) = elem_concat(l, r) {
        return Some(v);
    }
    let (model, elems): (_, alloc::vec::Vec<_>) = match (array_len(l), array_len(r)) {
        (Some(_), Some(_)) => (
            l,
            array_elements(l)?
                .into_iter()
                .chain(array_elements(r)?)
                .collect(),
        ),
        (Some(_), None) => (
            l,
            array_elements(l)?.into_iter().chain([r.clone()]).collect(),
        ),
        (None, Some(_)) => (
            r,
            core::iter::once(l.clone())
                .chain(array_elements(r)?)
                .collect(),
        ),
        _ => return None,
    };
    if matches!(model, Value::RecordArray(_)) {
        let records = elems
            .iter()
            .all(|e| matches!(e, Value::Composite(_) | Value::Null));
        return records.then(|| Value::RecordArray(elems));
    }
    let (a, b) = (element_type(l)?, element_type(r)?);
    if a == b {
        return array_rebuild(model, &elems);
    }
    // varchar and text meet as the left operand's type
    if category(a) == Some(Category::Text) && category(b) == Some(Category::Text) {
        let left = match l {
            Value::VarcharArray(_) => Value::VarcharArray(alloc::vec::Vec::new()),
            _ => Value::TextArray(alloc::vec::Vec::new()),
        };
        return array_rebuild(&left, &elems);
    }
    let to = common(a, b)?;
    let elems = elems
        .into_iter()
        .map(|e| match e {
            Value::Null => Some(Value::Null),
            e => crate::conversions::coerce_value(e, to, "", 0).ok(),
        })
        .collect::<Option<alloc::vec::Vec<_>>>()?;
    array_rebuild(&empty_array(to)?, &elems)
}

/// An array of json or jsonb, which holds its elements as text, and a
/// text beside it read as one of its elements, as PG reads an untyped
/// literal there (a varchar array meets text as its left operand's type).
pub(crate) fn text_held(
    arr: &Value<'static>,
    el: &Value<'static>,
    prepend: bool,
) -> Option<Result<Value<'static>, EvalError>> {
    let (Value::JsonArray(items) | Value::JsonbArray(items)) = arr else {
        return None;
    };
    if !matches!(el, Value::Text(_) | Value::Json(_)) {
        return None;
    }
    let ty = arr
        .data_type()
        .and_then(crate::conversions::array_element_type)?;
    let read = match crate::conversions::coerce_value(el.clone(), ty, "", 0) {
        Ok(v) => v,
        Err(e) => return Some(Err(crate::range_user::eval_error(e))),
    };
    let mut items = items.clone();
    items.insert(
        if prepend { 0 } else { items.len() },
        Some(crate::eval::value_to_text(&read)),
    );
    Some(Ok(match arr {
        Value::JsonArray(_) => Value::JsonArray(items),
        _ => Value::JsonbArray(items),
    }))
}

/// `||` on an array kept as element text (`cidr[]`, `bit[]`, `name[]`):
/// two of one element type, or one and a value it reads as an element.
fn elem_concat(l: &Value<'static>, r: &Value<'static>) -> Option<Value<'static>> {
    let item = |v: &Value<'static>| (!v.is_null()).then(|| crate::eval::value_to_text(v));
    let (e, items) = match (l, r) {
        (Value::ElemArray(a, x), Value::ElemArray(b, y)) if a == b => {
            (*a, x.iter().chain(y).cloned().collect())
        }
        (Value::ElemArray(e, x), v) if array_len(v).is_none() => {
            (*e, x.iter().cloned().chain([item(v)]).collect())
        }
        (v, Value::ElemArray(e, x)) if array_len(v).is_none() => (
            *e,
            core::iter::once(item(v)).chain(x.iter().cloned()).collect(),
        ),
        _ => return None,
    };
    crate::elem_arrays::from_items(e, items).ok()
}

/// `array_append` / `array_prepend` on an array without an arm of its
/// own: the element joins it, both first brought to the type they share; a
/// NULL array is the element's array of it alone.
pub(crate) fn with_element(
    arr: &Value<'static>,
    el: &Value<'static>,
    prepend: bool,
) -> Option<Value<'static>> {
    if arr.is_null() {
        return Some(crate::conversions::array_literal_widen(alloc::vec![
            el.clone()
        ]));
    }
    // an array of rows takes a row
    if let Value::RecordArray(items) = arr
        && matches!(el, Value::Composite(_) | Value::Null)
    {
        let mut items = items.clone();
        let at = if prepend { 0 } else { items.len() };
        items.insert(at, el.clone());
        return Some(Value::RecordArray(items));
    }
    if matches!(arr, Value::ElemArray(..)) && array_len(el).is_none() {
        return if prepend {
            elem_concat(el, arr)
        } else {
            elem_concat(arr, el)
        };
    }
    if el.is_null() {
        let mut elems = array_elements(arr)?;
        if prepend {
            elems.insert(0, Value::Null);
        } else {
            elems.push(Value::Null);
        }
        return array_rebuild(arr, &elems);
    }
    if array_len(el).is_some() {
        return None;
    }
    if prepend {
        concat(el, arr)
    } else {
        concat(arr, el)
    }
}

/// PostgreSQL's refusal of an array beside an array or value whose type it
/// shares nothing with: `integer[] || boolean[]`, `boolean[] || integer`.
pub(super) fn refused(l: &Value<'static>, r: &Value<'static>) -> Option<EvalError> {
    array_len(l).or(array_len(r))?;
    let (a, b) = (category(element_type(l)?)?, category(element_type(r)?)?);
    // a timestamptz value reaches `||` already rendered as text, so a text
    // value beside an array proves nothing
    let text_value = |v: &Value<'_>| array_len(v).is_none() && matches!(v, Value::Text(_));
    (a != b && !text_value(l) && !text_value(r))
        .then(|| super::no_such_operator(spg_sql::ast::BinOp::Concat, l, r))
}

/// An array's element type, or a scalar's own.
fn element_type(v: &Value<'_>) -> Option<DataType> {
    let t = v.data_type()?;
    Some(crate::conversions::array_element_type(t).unwrap_or(t))
}

#[derive(PartialEq)]
enum Category {
    Numeric,
    DateTime,
    Bool,
    Text,
}

fn category(t: DataType) -> Option<Category> {
    Some(match t {
        DataType::SmallInt
        | DataType::Int
        | DataType::BigInt
        | DataType::Numeric { .. }
        | DataType::Real
        | DataType::Float => Category::Numeric,
        DataType::Date | DataType::Timestamp | DataType::Timestamptz => Category::DateTime,
        DataType::Bool => Category::Bool,
        DataType::Text | DataType::Varchar(_) => Category::Text,
        _ => return None,
    })
}

/// The type two element types are both brought to: the wider number, or a
/// date widened to a timestamp. A timestamptz is left alone, because a date
/// becomes one only on the session's clock.
fn common(a: DataType, b: DataType) -> Option<DataType> {
    let rank = |t: DataType| match t {
        DataType::SmallInt => Some(0),
        DataType::Int => Some(1),
        DataType::BigInt => Some(2),
        DataType::Numeric { .. } => Some(3),
        DataType::Real => Some(4),
        DataType::Float => Some(5),
        _ => None,
    };
    match (rank(a), rank(b), a, b) {
        (Some(x), Some(y), ..) => match if x >= y { a } else { b } {
            DataType::Numeric { .. } => Some(DataType::Numeric {
                precision: 0,
                scale: 0,
            }),
            t => Some(t),
        },
        (_, _, DataType::Date, DataType::Timestamp)
        | (_, _, DataType::Timestamp, DataType::Date) => Some(DataType::Timestamp),
        _ => None,
    }
}

fn empty_array(t: DataType) -> Option<Value<'static>> {
    Some(match t {
        DataType::SmallInt => Value::SmallIntArray(alloc::vec::Vec::new()),
        DataType::Int => Value::IntArray(alloc::vec::Vec::new()),
        DataType::BigInt => Value::BigIntArray(alloc::vec::Vec::new()),
        DataType::Numeric { .. } => Value::NumericArray(alloc::vec::Vec::new()),
        DataType::Real => Value::RealArray(alloc::vec::Vec::new()),
        DataType::Float => Value::FloatArray(alloc::vec::Vec::new()),
        DataType::Timestamp => Value::TimestampArray(alloc::vec::Vec::new()),
        _ => return None,
    })
}
