//! Sort keys of the types PostgreSQL 18.6 orders by something other than a
//! number: bytes, a bit string, a tuple id, a text-search query, a
//! multirange, an oid vector.

use spg_storage::Value;

use crate::orderby::OrderKey;

fn count(n: usize) -> OrderKey {
    OrderKey::Int(i128::try_from(n).unwrap_or(i128::MAX))
}

/// How `a` and `b`, of one of the types only a key orders, sort.
pub(crate) fn same_type_cmp(a: &Value, b: &Value) -> Option<core::cmp::Ordering> {
    let keyed = |v: &Value| {
        matches!(
            v,
            Value::BitString { .. }
                | Value::Tid(..)
                | Value::TsQuery(_)
                | Value::Multirange { .. }
                | Value::OidVector(_)
        )
    };
    if !keyed(a) || core::mem::discriminant(a) != core::mem::discriminant(b) {
        return None;
    }
    Some(crate::orderby::order_key_elem_cmp(&key(a)?, &key(b)?))
}

/// `v`'s key, `None` for a type keyed elsewhere.
pub(super) fn key(v: &Value) -> Option<OrderKey> {
    Some(match v {
        Value::Bytes(b) => OrderKey::Bytes(b.as_ref().into()),
        // arbitrary-precision NUMERIC sorts by exact value
        Value::NumericBig(b) => {
            OrderKey::Numeric(alloc::boxed::Box::new(spg_storage::NumericKey::from_big(b)))
        }
        Value::TsVector(l) => crate::fts::tsvector_order_key(l),
        Value::TsQuery(q) => crate::fts::tsquery_order::order_key(q),
        Value::Uuid(u) => OrderKey::Bytes(u[..].into()),
        Value::Macaddr(m) => OrderKey::Bytes(m[..].into()),
        Value::Macaddr8(m) => OrderKey::Bytes(m[..].into()),
        Value::PgLsn(l) => OrderKey::Bytes(l.to_be_bytes()[..].into()),
        // the family, then the address, then the mask
        Value::Inet { family, bits, addr } | Value::Cidr { family, bits, addr } => {
            let mut key = alloc::vec::Vec::with_capacity(18);
            key.push(*family);
            key.extend_from_slice(addr);
            key.push(*bits);
            OrderKey::Bytes(key.into())
        }
        // bit by bit, a string that is a prefix of another first: the
        // order of its digits as text
        Value::BitString { nbits, bytes } => OrderKey::Bytes(
            (0..*nbits as usize)
                .map(|i| b'0' + ((bytes[i / 8] >> (7 - i % 8)) & 1))
                .collect::<alloc::vec::Vec<u8>>()
                .into(),
        ),
        Value::Tid(block, offset) => OrderKey::Array(alloc::vec![
            OrderKey::Int(i128::from(*block)),
            OrderKey::Int(i128::from(*offset)),
        ]),
        // length first
        Value::OidVector(oids) => OrderKey::Array(
            core::iter::once(count(oids.len()))
                .chain(oids.iter().map(|o| OrderKey::Int(i128::from(*o))))
                .collect(),
        ),
        // range by range, each as a range sorts, a shorter list first on a tie
        Value::Multirange { kind, ranges } => OrderKey::Array(
            ranges
                .iter()
                .map(|r| {
                    super::value_to_order_key(&Value::Range {
                        kind: *kind,
                        lower: r.lower.clone(),
                        upper: r.upper.clone(),
                        lower_inc: r.lower_inc,
                        upper_inc: r.upper_inc,
                        empty: r.empty,
                    })
                })
                .collect::<Result<_, _>>()
                .ok()?,
        ),
        _ => return None,
    })
}
