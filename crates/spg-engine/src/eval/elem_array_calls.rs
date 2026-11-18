//! The array functions over an array kept as element text (`cidr[]`,
//! `macaddr[]`, `bit[]`, `name[]`): they work on it as on a `text[]` of its
//! elements, a value standing for an element first read by the element type
//! (so `'1.2.3.0/24'` and `'1.2.3/24'` meet), and an array they answer is of
//! the element type again.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ArrayElem, Value};

use super::{EvalContext, EvalError};

/// Functions whose array arguments and answer share one element type.
const SHAPED: [&str; 9] = [
    "array_cat",
    "array_remove",
    "array_replace",
    "array_reverse",
    "array_sort",
    "trim_array",
    "array_shuffle",
    "array_sample",
    "array_append",
];

/// `name(args)` when an argument is such an array; `None` otherwise.
pub(super) fn call(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let e = args.iter().find_map(|a| match a {
        Value::ElemArray(e, _) => Some(*e),
        _ => None,
    })?;
    if !SHAPED.contains(&name) {
        return None;
    }
    Some(run(name, e, args, ctx))
}

fn run(
    name: &str,
    e: ArrayElem,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    // the elements a call compares with stand where the arrays do
    let elements = matches!(name, "array_remove" | "array_replace" | "array_append");
    let mut text = Vec::with_capacity(args.len());
    for (i, a) in args.iter().enumerate() {
        text.push(match a {
            Value::ElemArray(_, items) => Value::TextArray(items.clone()),
            Value::Null => Value::Null,
            // an untyped array literal beside one is one of its kind
            Value::Text(t) if name == "array_cat" => {
                let ty = spg_storage::DataType::ElemArray(e);
                match crate::conversions::coerce_value(Value::text(t.as_ref()), ty, "", 0) {
                    Ok(Value::ElemArray(_, items)) => Value::TextArray(items),
                    Ok(other) => other,
                    Err(err) => return Err(crate::plpgsql::errors::engine_to_eval(err)),
                }
            }
            v if elements && i > 0 => Value::text(canonical(e, v)?),
            v => v.clone().into_owned(),
        });
    }
    let out = super::functions::apply_function(name, &text, ctx)?;
    Ok(match out {
        Value::TextArray(items) => Value::ElemArray(e, items),
        other => other,
    })
}

/// A value as the element type writes it.
fn canonical(e: ArrayElem, v: &Value<'_>) -> Result<String, EvalError> {
    let item = Some(super::value_to_text(v));
    match crate::elem_arrays::from_items(e, alloc::vec![item]) {
        Ok(Value::ElemArray(_, mut items)) => Ok(items.pop().flatten().unwrap_or_default()),
        Ok(_) => Ok(String::new()),
        Err(err) => Err(crate::plpgsql::errors::engine_to_eval(err)),
    }
}

/// The two sides of `@>`, `<@` or `&&` as arrays of one element type kept
/// as text, an untyped array literal read as the other side's type.
pub(super) fn operands(
    l: &Value<'_>,
    r: &Value<'_>,
) -> Option<(Vec<Option<String>>, Vec<Option<String>>)> {
    let e = match (l, r) {
        (Value::ElemArray(e, _), _) | (_, Value::ElemArray(e, _)) => *e,
        _ => return None,
    };
    let side = |v: &Value<'_>| -> Option<Vec<Option<String>>> {
        match v {
            Value::ElemArray(x, items) if *x == e => Some(items.clone()),
            Value::Text(s) => match crate::conversions::coerce_value(
                Value::text(s.as_ref()),
                spg_storage::DataType::ElemArray(e),
                "",
                0,
            ) {
                Ok(Value::ElemArray(_, items)) => Some(items),
                _ => None,
            },
            _ => None,
        }
    };
    Some((side(l)?, side(r)?))
}
