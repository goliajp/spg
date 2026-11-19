//! The order PostgreSQL sorts arrays in.

use alloc::vec::Vec;

use spg_storage::{ArrayDim, Value};

use crate::EngineError;
use crate::orderby::OrderKey;

use crate::eval::values::{array_elements, array_len};

/// Two arrays in PostgreSQL's `array_cmp` order: element by element in
/// row-major order with `elem`, a NULL element after any other, and on a
/// common prefix the fewer elements first, then the fewer dimensions, the
/// shorter dimensions and the lower bounds. `None` unless both are arrays.
pub(crate) fn array_order(
    a: &Value,
    b: &Value,
    elem: fn(&Value, &Value) -> core::cmp::Ordering,
) -> Option<core::cmp::Ordering> {
    use core::cmp::Ordering;
    let (x, dx) = parts(a)?;
    let (y, dy) = parts(b)?;
    for (p, q) in x.iter().zip(&y) {
        let o = match (p, q) {
            (Value::Null, Value::Null) => Ordering::Equal,
            (Value::Null, _) => Ordering::Greater,
            (_, Value::Null) => Ordering::Less,
            _ => elem(p, q),
        };
        if o != Ordering::Equal {
            return Some(o);
        }
    }
    let lens = |d: &[ArrayDim]| d.iter().map(|&(_, n)| n).collect::<Vec<_>>();
    let lowers = |d: &[ArrayDim]| d.iter().map(|&(l, _)| l).collect::<Vec<_>>();
    Some(
        x.len()
            .cmp(&y.len())
            .then_with(|| dx.len().cmp(&dy.len()))
            .then_with(|| lens(&dx).cmp(&lens(&dy)))
            .then_with(|| lowers(&dx).cmp(&lowers(&dy))),
    )
}

/// An array's elements in row-major order and its dimensions.
fn parts(v: &Value) -> Option<(Vec<Value<'static>>, Vec<ArrayDim>)> {
    let (dims, items) = shape(v)?;
    Some((array_elements(&items)?, dims))
}

/// An array's dimensions (none when it is empty) and its elements as a
/// plain array, whichever form it has.
pub(crate) fn shape(v: &Value) -> Option<(Vec<ArrayDim>, Value<'static>)> {
    if let Value::Shaped(s) = v {
        return Some((s.dims.clone(), s.items.clone()));
    }
    if let (Some((r, c)), Some(flat)) = (
        crate::eval::values::array_2d_dims(v),
        crate::eval::values::flatten_2d(v),
    ) {
        return Some((alloc::vec![(1, r as u32), (1, c as u32)], flat));
    }
    let n = array_len(v)?;
    let dims = if n == 0 {
        Vec::new()
    } else {
        alloc::vec![(crate::array_shape::lower_bound(v), n as u32)]
    };
    Some((dims, v.clone().into_owned()))
}

/// The ORDER BY key of an array: its elements' keys in row-major order (a
/// NULL element after every value), then a key below any element and its
/// shape, so that on a common prefix fewer elements sort first and then
/// fewer dimensions, shorter ones and lower bounds, as `array_order` does.
/// `None` for a value that is not an array.
pub(crate) fn order_key(
    v: &Value,
    elem: fn(&Value) -> Result<OrderKey, EngineError>,
) -> Option<Result<OrderKey, EngineError>> {
    let (dims, items) = shape(v)?;
    let mut keys = Vec::new();
    for e in array_elements(&items)? {
        keys.push(match e {
            Value::Null => OrderKey::NullBig,
            e => match elem(&e) {
                Ok(k) => k,
                Err(err) => return Some(Err(err)),
            },
        });
    }
    let ints = |xs: Vec<i128>| OrderKey::Array(xs.into_iter().map(OrderKey::Int).collect());
    keys.push(OrderKey::NullSmall);
    keys.push(OrderKey::Array(alloc::vec![
        OrderKey::Int(dims.len() as i128),
        ints(dims.iter().map(|&(_, n)| i128::from(n)).collect()),
        ints(dims.iter().map(|&(l, _)| i128::from(l)).collect()),
    ]));
    Some(Ok(OrderKey::Array(keys)))
}
