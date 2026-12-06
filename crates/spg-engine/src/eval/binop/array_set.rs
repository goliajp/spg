//! Membership comparisons between SQL arrays.

use alloc::vec::Vec;
use spg_storage::Value;

/// Elements of a scalar array Value normalised for equality
/// (integers widen to BigInt so int4[] and int8[] compare), plus a
/// flag for NULL elements. `None` for non-array operands.
pub(super) fn array_scalar_elems(v: &Value<'_>) -> Option<(Vec<Value<'static>>, bool)> {
    fn collect<T: Clone>(
        items: &[Option<T>],
        f: impl Fn(T) -> Value<'static>,
    ) -> (Vec<Value<'static>>, bool) {
        let mut has_null = false;
        let mut out = Vec::with_capacity(items.len());
        for o in items {
            match o {
                Some(x) => out.push(f(x.clone())),
                None => has_null = true,
            }
        }
        (out, has_null)
    }
    Some(match v {
        Value::Shaped(a) if !crate::replay_mode::older_release() => {
            return array_scalar_elems(&a.items);
        }
        Value::TextArray(i) => collect(i, Value::text),
        Value::IntArray(i) => collect(i, |x| Value::BigInt(i64::from(x))),
        Value::SmallIntArray(i) => collect(i, |x| Value::BigInt(i64::from(x))),
        Value::BigIntArray(i) => collect(i, Value::BigInt),
        Value::FloatArray(i) => collect(i, Value::Float),
        Value::BoolArray(i) => collect(i, Value::Bool),
        Value::DateArray(i) => collect(i, Value::Date),
        Value::TimestampArray(i) => collect(i, Value::Timestamp),
        _ => return None,
    })
}

/// `l @> r` for scalar arrays: every non-NULL element of `r` appears
/// in `l`; a NULL element on the right can never be contained (PG
/// semantics), and the empty array is contained in everything.
pub(super) fn array_contains_all(l: &Value<'_>, r: &Value<'_>) -> bool {
    let (left, _) = array_scalar_elems(l).expect("caller guards array");
    let (right, right_nulls) = array_scalar_elems(r).expect("caller guards array");
    if right_nulls {
        return false;
    }
    right.iter().all(|b| left.contains(b))
}
