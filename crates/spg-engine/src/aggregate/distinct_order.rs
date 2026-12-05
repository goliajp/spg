//! The order a DISTINCT collection aggregate with no ORDER BY of its own
//! emits its values in.
//!
//! PostgreSQL dedups a DISTINCT aggregate by sorting its input, so
//! `array_agg(DISTINCT x)` / `string_agg(DISTINCT x, ',')` come out in sort
//! order: an enum by member order, text by the argument's collation (the
//! database's when nothing declares one), NULLs last.

use alloc::vec::Vec;
use core::cmp::Ordering;

use spg_storage::Value;

/// Sort `items` as the DISTINCT dedup sort orders them. `collation` is the
/// argument's derived collation; MySQL keeps its own folding comparison.
pub(super) fn sort(
    items: &mut Vec<Value<'static>>,
    labels: Option<&[alloc::string::String]>,
    collation: Option<&str>,
    mysql: bool,
) {
    let collation = collation.filter(|_| !mysql);
    items.sort_by(|a, b| {
        if let Some(labels) = labels
            && !matches!(a, Value::Null)
            && !matches!(b, Value::Null)
            && let Some(ord) = crate::eval::enum_ord_cmp(labels, a, b)
        {
            return ord;
        }
        let ord =
            crate::orderby::order_by_value_cmp_coll(false, Some(false), a, b, mysql, collation);
        // two texts a non-deterministic comparison calls equal still sort apart, as byte order does
        match (ord, a, b) {
            (Ordering::Equal, Value::Text(x), Value::Text(y)) => x.as_bytes().cmp(y.as_bytes()),
            _ => ord,
        }
    });
}
