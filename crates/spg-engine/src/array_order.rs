//! The order PostgreSQL sorts arrays in.

use spg_storage::Value;

use crate::eval::values::{array_elements, array_len};

/// Two arrays in PostgreSQL's `array_cmp` order: element by element with
/// `elem`, a NULL element after any other, and on a common prefix the
/// shorter first. `None` unless both are arrays.
pub(crate) fn array_order(
    a: &Value,
    b: &Value,
    elem: fn(&Value, &Value) -> core::cmp::Ordering,
) -> Option<core::cmp::Ordering> {
    use core::cmp::Ordering;
    array_len(a)?;
    array_len(b)?;
    let (x, y) = (array_elements(a)?, array_elements(b)?);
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
    let lower = crate::array_shape::lower_bound;
    Some(x.len().cmp(&y.len()).then_with(|| lower(a).cmp(&lower(b))))
}
