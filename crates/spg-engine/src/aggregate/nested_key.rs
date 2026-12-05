//! Group and distinct keys of values that hold other values.
//!
//! A record, an array of records, a numeric array and an array of more
//! than one dimension key by the keys of the values inside them, so two
//! of them that `=` calls equal share one key: `(1.0,a)` and `(1.00,a)`,
//! or `{1.0}` and `{1.00}`, are one group. Field names take no part, as
//! they take none in record `=`.

use alloc::string::String;
use core::fmt::Write;

use spg_storage::Value;

/// Appends the key of `v` to `out` when `v` is one of these values.
pub(super) fn push(v: &Value, out: &mut String) -> bool {
    match v {
        Value::Composite(fields) => {
            out.push('(');
            for (_, f) in fields {
                super::encode_one_raw(out, f);
            }
            out.push_str(")|");
        }
        Value::RecordArray(items) => {
            out.push('[');
            for item in items {
                super::encode_one_raw(out, item);
            }
            out.push_str("]|");
        }
        Value::NumericArray(items) => {
            out.push_str("D[");
            for item in items {
                match item {
                    Some(n) => super::encode_one_raw(out, &n.to_value()),
                    None => out.push_str("N|"),
                }
            }
            out.push_str("]|");
        }
        // the bounds of every dimension, then the elements' keys: `{1,2,3,4}`,
        // `{{1,2},{3,4}}` and `[0:1][1:2]={{1,2},{3,4}}` are three values
        Value::Shaped(a) => {
            out.push_str("A[");
            for &(lower, len) in &a.dims {
                let _ = write!(out, "{lower}:{len},");
            }
            out.push(']');
            super::encode_one_raw(out, &a.items);
        }
        _ => return false,
    }
    true
}
