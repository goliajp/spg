//! `||` on the array types without an arm of their own: two arrays of one
//! type concatenate, and an element is appended or prepended.

use spg_storage::Value;

use super::super::values::{array_elements, array_len, array_rebuild};

/// The concatenation, or `None` when `l` and `r` are not two arrays of one
/// type or an array and a value of its element type.
pub(super) fn concat(l: &Value<'static>, r: &Value<'static>) -> Option<Value<'static>> {
    let (model, elems): (_, alloc::vec::Vec<_>) = match (array_len(l), array_len(r)) {
        (Some(_), Some(_)) if l.data_type() == r.data_type() => (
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
    array_rebuild(model, &elems)
}
