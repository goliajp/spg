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
