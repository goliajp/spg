//! The DISTINCT and set-operation hash of the values that are not plain
//! scalars: arrays, json, ranges and multiranges, vectors, intervals,
//! network, catalog and text-search values, and the rest.
//!
//! Values `orderby::value_cmp` finds equal must hash alike; unequal ones may
//! collide, since a bucket is checked exactly. A type that put all its values
//! in one bucket made a DISTINCT over n rows of d distinct values compare
//! about n × d pairs: 300,000 rows of 5,000 distinct arrays ran for minutes.

use core::hash::Hasher;

use spg_storage::{RangeKind, Value};

use super::norm_hash_value as scalar;
use crate::json::JsonValue;

const TAG_ARRAY: u8 = 0x80;
const TAG_JSON: u8 = 0x81;
const TAG_JSON_TEXT: u8 = 0x82;
const TAG_RANGE: u8 = 0x83;
const TAG_EMPTY_RANGE: u8 = 0x84;
const TAG_MULTIRANGE: u8 = 0x85;
const TAG_VECTOR: u8 = 0x86;
const TAG_INTERVAL: u8 = 0x87;
const TAG_HSTORE: u8 = 0x88;
const TAG_TSVECTOR: u8 = 0x89;
const TAG_TSQUERY: u8 = 0x8a;
const TAG_BITS: u8 = 0x8b;
const TAG_TID: u8 = 0x8c;
const TAG_INET: u8 = 0x8d;
const TAG_CIDR: u8 = 0x8e;
const TAG_MACADDR: u8 = 0x8f;
const TAG_MACADDR8: u8 = 0x90;
const TAG_LSN: u8 = 0x91;
const TAG_XID: u8 = 0x92;
const TAG_CID: u8 = 0x93;
const TAG_DEBUG: u8 = 0x94;
const TAG_ZERO_DATE: u8 = 0x95;

/// Hash `v`, which `norm_hash_value` has no arm for.
pub(super) fn hash<H: Hasher>(v: &Value<'static>, h: &mut H) {
    match v {
        // a month is 30 days and a day 24 hours: '1 day' = '24 hours'
        Value::Interval {
            months,
            days,
            micros,
            kind,
        } => {
            h.write_u8(TAG_INTERVAL);
            h.write_i8(kind.rank());
            h.write_i128(
                (i128::from(*months) * 30 + i128::from(*days)) * 86_400_000_000
                    + i128::from(*micros),
            );
        }
        // equal hstores hold the same pairs, in whatever order they came
        Value::Hstore(pairs) => {
            let sum = pairs.iter().fold(0u64, |acc, (k, val)| {
                let mut f = Fnv::default();
                f.write(k.as_bytes());
                f.write_u8(u8::from(val.is_some()));
                f.write(val.as_deref().unwrap_or_default().as_bytes());
                acc.wrapping_add(f.finish())
            });
            h.write_u8(TAG_HSTORE);
            h.write_usize(pairs.len());
            h.write_u64(sum);
        }
        Value::TsVector(lexemes) => {
            h.write_u8(TAG_TSVECTOR);
            h.write_usize(lexemes.len());
        }
        Value::TsQuery(_) => h.write_u8(TAG_TSQUERY),
        Value::BitString { nbits, .. } => {
            h.write_u8(TAG_BITS);
            h.write_u32(*nbits);
        }
        Value::Tid(block, offset) => {
            h.write_u8(TAG_TID);
            h.write_u32(*block);
            h.write_u32(*offset);
        }
        Value::Multirange { kind, ranges } => {
            let spans = crate::eval::binop::normalize_multirange(*kind, ranges);
            h.write_u8(TAG_MULTIRANGE);
            h.write_usize(spans.len());
            for (lo, li, up, ui) in &spans {
                bound(lo.as_ref(), *li, h);
                bound(up.as_ref(), *ui, h);
            }
        }
        Value::Range {
            kind,
            lower,
            upper,
            lower_inc,
            upper_inc,
            empty,
        } => range(*kind, (lower, *lower_inc), (upper, *upper_inc), *empty, h),
        Value::Vector(_) | Value::HalfVector(_) => {
            let cells = crate::eval::binop::vectors::cells(v);
            h.write_u8(TAG_VECTOR);
            h.write_usize(cells.len());
            for x in cells {
                // -0 equals 0
                h.write_u32((x + 0.0).to_bits());
            }
        }
        Value::Json(s) => match crate::json::parse(s) {
            Ok(j) => {
                h.write_u8(TAG_JSON);
                json(&j, h);
            }
            Err(_) => {
                h.write_u8(TAG_JSON_TEXT);
                h.write(s.as_bytes());
            }
        },
        Value::Inet { family, bits, addr } | Value::Cidr { family, bits, addr } => {
            h.write_u8(if matches!(v, Value::Inet { .. }) {
                TAG_INET
            } else {
                TAG_CIDR
            });
            h.write_u8(*family);
            h.write_u8(*bits);
            h.write(addr);
        }
        Value::Macaddr(m) => {
            h.write_u8(TAG_MACADDR);
            h.write(m);
        }
        Value::Macaddr8(m) => {
            h.write_u8(TAG_MACADDR8);
            h.write(m);
        }
        Value::PgLsn(l) => {
            h.write_u8(TAG_LSN);
            h.write_u64(*l);
        }
        Value::Xid(x) => {
            h.write_u8(TAG_XID);
            h.write_u32(*x);
        }
        Value::Cid(x) => {
            h.write_u8(TAG_CID);
            h.write_u32(*x);
        }
        // the two are equal
        Value::ZeroDate | Value::ZeroTimestamp => h.write_u8(TAG_ZERO_DATE),
        // a catalog reference equals its oid as a bigint
        Value::RegClass(oid, _)
        | Value::RegProc(oid, _)
        | Value::RegType(oid, _)
        | Value::Reg(_, oid, _) => scalar(&Value::BigInt(*oid), h),
        _ => {
            if let Some((dims, items)) = crate::array_order::shape(v)
                && let Some(elements) = crate::eval::values::array_elements(&items)
            {
                h.write_u8(TAG_ARRAY);
                h.write_usize(elements.len());
                h.write_usize(dims.len());
                for (lower, len) in dims {
                    h.write_i32(lower);
                    h.write_u32(len);
                }
                for e in &elements {
                    scalar(e, h);
                }
                return;
            }
            // the rest compare by their debug rendering, so hash that
            h.write_u8(TAG_DEBUG);
            h.write(alloc::format!("{v:?}").as_bytes());
        }
    }
}

type Bound = Option<alloc::boxed::Box<Value<'static>>>;

/// A range as its canonical bounds, since `[1,3)` is `(0,2]`; every empty
/// range is equal to every other.
fn range<H: Hasher>(
    kind: RangeKind,
    (lower, lower_inc): (&Bound, bool),
    (upper, upper_inc): (&Bound, bool),
    empty: bool,
    h: &mut H,
) {
    if empty {
        h.write_u8(TAG_EMPTY_RANGE);
        return;
    }
    let (lo, li, up, ui) =
        crate::eval::binop::range_canonical(kind, lower, upper, lower_inc, upper_inc);
    h.write_u8(TAG_RANGE);
    bound(lo.as_ref(), li, h);
    bound(up.as_ref(), ui, h);
}

/// A bound: its presence and inclusivity, and its value where bounds
/// compare as `norm_hash_value` hashes them. A text bound may compare
/// under a collation or as a record's text, so its value is left out.
fn bound<H: Hasher>(v: Option<&Value<'static>>, inc: bool, h: &mut H) {
    let Some(v) = v else {
        h.write_u8(0);
        return;
    };
    h.write_u8(1 + u8::from(inc));
    if matches!(
        v,
        Value::SmallInt(_)
            | Value::Int(_)
            | Value::BigInt(_)
            | Value::Float(_)
            | Value::Numeric { .. }
            | Value::Date(_)
            | Value::Timestamp(_)
    ) {
        scalar(v, h);
    }
}

/// A json value as `jsonb_compare` orders it: numbers by value, objects
/// pair by pair in their stored order.
fn json<H: Hasher>(j: &JsonValue, h: &mut H) {
    match j {
        JsonValue::Null => h.write_u8(0),
        JsonValue::String(s) => {
            h.write_u8(1);
            h.write_usize(s.len());
            h.write(s.as_bytes());
        }
        JsonValue::Number(_) | JsonValue::NumberText(_) if crate::replay_mode::older_release() => {
            let x = match j {
                JsonValue::Number(x) => *x,
                JsonValue::NumberText(s) => s.parse::<f64>().unwrap_or(0.0),
                _ => 0.0,
            };
            h.write_u8(2);
            h.write_u64((x + 0.0).to_bits());
        }
        JsonValue::Number(_) | JsonValue::NumberText(_) => {
            let key = crate::json::json_number_key(j).expect("JSON number");
            h.write_u8(2);
            h.write_usize(key.len());
            h.write(key.as_bytes());
        }
        JsonValue::Bool(b) => {
            h.write_u8(3);
            h.write_u8(u8::from(*b));
        }
        JsonValue::Array(items) => {
            h.write_u8(4);
            h.write_usize(items.len());
            for e in items {
                json(e, h);
            }
        }
        JsonValue::Object(pairs) => {
            h.write_u8(5);
            h.write_usize(pairs.len());
            for (k, e) in pairs {
                h.write_usize(k.len());
                h.write(k.as_bytes());
                json(e, h);
            }
        }
    }
}

/// FNV-1a, for hashing an hstore's pairs one at a time.
struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
}
