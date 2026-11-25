//! The keys a batched correlated subquery's map or set is built with, from
//! the inner columns' values, and probed with, from the outer side's. The
//! two sides need not share a type for `=` to call their values equal
//! (`q.b = o.i` with a bigint and an integer, an `oid` and a `regproc`), so
//! both take the equi-join key, which drops the width and keys a reg value
//! by its oid. A float compares with any number as float8: where the inner
//! values are floats an exact probe is keyed by its float8 value, and where
//! they are exact a float probe cannot be answered from the keys at all, as
//! more than one exact value may have the probe's float8 value.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

use crate::aggregate::{JoinKeyMode, encode_join_key_refs};

fn is_float(v: &Value<'_>) -> bool {
    matches!(v, Value::Float(_) | Value::Real(_))
}

fn encode(vals: &[Value<'_>], floats: &[bool]) -> String {
    let refs: Vec<&Value<'_>> = vals.iter().collect();
    let modes: Vec<JoinKeyMode> = (floats.iter())
        .map(|&as_float| JoinKeyMode {
            fold: false,
            as_float,
        })
        .collect();
    let mut out = String::new();
    encode_join_key_refs(&refs, &mut out, &modes);
    out
}

/// For each of the `n` key positions, whether the inner values there are
/// floats, read off the first one that is not NULL.
pub(crate) fn float_positions<'a>(
    rows: impl Iterator<Item = &'a [Value<'a>]> + Clone,
    n: usize,
) -> Vec<bool> {
    (0..n)
        .map(|i| {
            (rows.clone())
                .filter_map(|r| r.get(i))
                .find(|v| !matches!(v, Value::Null))
                .is_some_and(is_float)
        })
        .collect()
}

/// The key of an inner tuple.
pub(crate) fn of(vals: &[Value<'_>]) -> String {
    let floats: Vec<bool> = vals.iter().map(is_float).collect();
    encode(vals, &floats)
}

/// The key that finds `vals` among inner tuples keyed with these float
/// positions, or `None` when a float meets exact keys.
pub(crate) fn probe(floats: &[bool], vals: &[Value<'_>]) -> Option<String> {
    let unanswerable = |(v, &f): (&Value<'_>, &bool)| is_float(v) && !f;
    if vals.iter().zip(floats).any(unanswerable) {
        return None;
    }
    Some(encode(vals, floats))
}
