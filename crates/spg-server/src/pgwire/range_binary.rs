//! A range and a multirange in the binary format, as PostgreSQL 18.6's
//! `range_send` and `multirange_send` write them: a range is a flags byte
//! (empty, lower and upper inclusive, lower and upper infinite) and each
//! finite bound's length and binary value; a multirange is the count of its
//! ranges and each range's length and bytes.

use spg_storage::{RangeKind, Value};

const EMPTY: u8 = 0x01;
const LOWER_INC: u8 = 0x02;
const UPPER_INC: u8 = 0x04;
const LOWER_INF: u8 = 0x08;
const UPPER_INF: u8 = 0x10;

fn range(
    kind: RangeKind,
    bounds: [Option<&Value<'_>>; 2],
    inclusive: [bool; 2],
    empty: bool,
) -> Result<Vec<u8>, String> {
    if empty {
        return Ok(vec![EMPTY]);
    }
    let [lower, upper] = bounds;
    let mut flags = 0;
    for (set, flag) in [
        (inclusive[0], LOWER_INC),
        (inclusive[1], UPPER_INC),
        (lower.is_none(), LOWER_INF),
        (upper.is_none(), UPPER_INF),
    ] {
        if set {
            flags |= flag;
        }
    }
    let mut out = vec![flags];
    for b in [lower, upper].into_iter().flatten() {
        super::encode_binary_cell(&mut out, b, kind.element())?;
    }
    Ok(out)
}

pub(super) fn send(v: &Value<'_>) -> Result<Vec<u8>, String> {
    match v {
        Value::Range {
            kind,
            lower,
            upper,
            lower_inc,
            upper_inc,
            empty,
        } => range(
            *kind,
            [lower.as_deref(), upper.as_deref()],
            [*lower_inc, *upper_inc],
            *empty,
        ),
        Value::Multirange { kind, ranges } => {
            let mut out = u32::try_from(ranges.len())
                .map_err(|_| "too many ranges")?
                .to_be_bytes()
                .to_vec();
            for r in ranges {
                let bounds = [r.lower.as_deref(), r.upper.as_deref()];
                let bytes = range(*kind, bounds, [r.lower_inc, r.upper_inc], r.empty)?;
                out.extend_from_slice(
                    &u32::try_from(bytes.len())
                        .map_err(|_| "too long")?
                        .to_be_bytes(),
                );
                out.extend_from_slice(&bytes);
            }
            Ok(out)
        }
        Value::ElemArray(e, _) => {
            let items = spg_engine::range_user::array_items(v).ok_or("not a range array")?;
            let mut out = Vec::new();
            let has_null = items.iter().any(Option::is_none);
            for n in [i32::from(!items.is_empty()), i32::from(has_null)] {
                out.extend_from_slice(&n.to_be_bytes());
            }
            out.extend_from_slice(&e.elem_oid().to_be_bytes());
            if !items.is_empty() {
                let len = i32::try_from(items.len()).map_err(|_| "too many elements")?;
                out.extend_from_slice(&len.to_be_bytes());
                out.extend_from_slice(&1i32.to_be_bytes());
            }
            for item in &items {
                match item {
                    None => out.extend_from_slice(&(-1i32).to_be_bytes()),
                    Some(r) => {
                        let bytes = send(r)?;
                        out.extend_from_slice(
                            &i32::try_from(bytes.len())
                                .map_err(|_| "too long")?
                                .to_be_bytes(),
                        );
                        out.extend_from_slice(&bytes);
                    }
                }
            }
            Ok(out)
        }
        _ => Err(String::from("not a range")),
    }
}

/// Whether `v` is written by [`send`]: a range, a multirange, or an array of either.
pub(super) fn sends(v: &Value<'_>) -> bool {
    use spg_storage::ArrayElem as E;
    matches!(
        v,
        Value::Range { .. }
            | Value::Multirange { .. }
            | Value::ElemArray(E::Range(_) | E::Multirange(_), _)
    )
}
