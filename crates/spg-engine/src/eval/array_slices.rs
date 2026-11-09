//! `a[lo:hi]` of any 1-D array, through the element menu: only text, int
//! and bigint arrays could be sliced, and PostgreSQL 18.6 slices them all.

use alloc::vec::Vec;

use spg_storage::Value;

/// The slice `window(len)` picks, or `None` when `v` is no 1-D array.
pub(crate) fn slice(
    v: &Value<'_>,
    window: impl FnOnce(usize) -> (usize, usize),
) -> Option<Value<'static>> {
    let (s, e) = window(super::values::array_len(v)?);
    let elems: Vec<Value<'static>> = (s..e)
        .filter_map(|i| super::values::array_element_at(v, i))
        .collect();
    super::values::array_rebuild(v, &elems)
}

/// A catalog vector (`proargtypes`, `indkey`) is subscripted from 0, and its
/// slice is an ordinary array: the vector as its array, with the slice's
/// bounds moved to that array's 1-based subscripts.
pub(crate) fn from_vector(
    v: Value<'static>,
    lo: Option<i64>,
    hi: Option<i64>,
) -> (Value<'static>, Option<i64>, Option<i64>) {
    let array = match v {
        Value::OidVector(items) => {
            Value::BigIntArray(items.into_iter().map(|o| Some(i64::from(o))).collect())
        }
        Value::Int2Vector(items) => Value::SmallIntArray(items.into_iter().map(Some).collect()),
        // a shaped array's bounds count from its own lower bound
        Value::Shaped(a) if a.dims.len() == 1 => {
            let shift = 1 - i64::from(a.dims[0].0);
            let up = |b: Option<i64>| b.map(|b| b.saturating_add(shift));
            return (a.items, up(lo), up(hi));
        }
        other => return (other, lo, hi),
    };
    let up = |b: Option<i64>| b.map(|b| b.saturating_add(1));
    (array, up(lo), up(hi))
}
