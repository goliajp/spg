//! RANGE bounds with one value per key column, ordered column by column:
//! the first column where two bounds differ decides, and a `MINVALUE` or
//! `MAXVALUE` decides where it stands, since every column after it holds
//! the same.

use alloc::string::String;
use alloc::vec::Vec;

use core::cmp::Ordering;

use spg_storage::{Catalog, PartitionBound, PartitionRole, Value};

use super::bound_cmp;

/// `a` against `b`, and the column that decided: the first that differs,
/// the first both hold the same infinity at, else the last.
pub(crate) fn cmp_bounds(a: &[PartitionBound], b: &[PartitionBound]) -> (Ordering, usize) {
    let n = a.len().min(b.len());
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        let o = bound_cmp(x, y);
        if o != Ordering::Equal || is_infinite(x) {
            return (o, i);
        }
    }
    (Ordering::Equal, n.saturating_sub(1))
}

pub(crate) fn is_infinite(b: &PartitionBound) -> bool {
    matches!(b, PartitionBound::MinValue | PartitionBound::MaxValue)
}

/// A key column's value read as the kind `like` is: text against a text
/// bound, else as a routed key reads. `None` for NULL.
pub(crate) fn key_bound(key: &Value<'_>, like: &PartitionBound) -> Option<PartitionBound> {
    match (like, key) {
        (_, Value::Null) => None,
        (PartitionBound::Text(_), Value::Text(s)) => {
            Some(PartitionBound::Text(String::from(s.as_ref())))
        }
        (PartitionBound::Value(_), k) => Some(PartitionBound::Value(k.clone().into_owned())),
        _ => super::value_to_bound(key),
    }
}

/// The key columns' values as bounds, read as `like`'s columns are, or a
/// finite one where `like` holds an infinity; `None` when any is NULL.
pub(crate) fn key_tuple(
    keys: &[Value<'_>],
    lower: &[PartitionBound],
    upper: &[PartitionBound],
) -> Option<Vec<PartitionBound>> {
    let mut out = Vec::with_capacity(keys.len());
    for (i, k) in keys.iter().enumerate() {
        let like = match (lower.get(i), upper.get(i)) {
            (Some(l), _) if !is_infinite(l) => l,
            (_, Some(u)) => u,
            (Some(l), None) => l,
            (None, None) => &PartitionBound::MinValue,
        };
        out.push(key_bound(k, like)?);
    }
    Some(out)
}

/// Whether `[lower, upper)` holds the row whose key columns are `keys`.
pub(crate) fn range_holds(
    lower: &[PartitionBound],
    upper: &[PartitionBound],
    keys: &[Value<'_>],
) -> bool {
    let Some(t) = key_tuple(keys, lower, upper) else {
        return false;
    };
    cmp_bounds(lower, &t).0 != Ordering::Greater && cmp_bounds(&t, upper).0 == Ordering::Less
}

/// Why a new range `[lower, upper)` cannot join its siblings, and the
/// value PostgreSQL points at: which side, which column.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RangeRefusal {
    Empty {
        column: usize,
    },
    Overlaps {
        with: String,
        upper: bool,
        column: usize,
    },
}

/// The RANGE partitions of `parent` other than `except`, each with its bounds.
pub(crate) fn range_siblings(
    cat: &Catalog,
    parent: &str,
    except: &str,
) -> Vec<(String, Vec<PartitionBound>, Vec<PartitionBound>)> {
    (super::children_of_parent(cat, parent).into_iter())
        .filter(|c| c != except)
        .filter_map(|c| match &super::keyed(cat, &c)?.schema().partition_role {
            Some(PartitionRole::Range { lower, upper, .. }) => {
                Some((c, lower.clone(), upper.clone()))
            }
            _ => None,
        })
        .collect()
}

/// Whether `[lower, upper)` is empty or reaches into a sibling. A lower
/// bound inside a sibling is pointed at where it differs from that
/// sibling's lower bound (its first value when they are equal); a lower
/// bound in a gap whose upper bound passes the next sibling's lower bound,
/// at the upper value that passes it.
pub(crate) fn check_new_range(
    lower: &[PartitionBound],
    upper: &[PartitionBound],
    siblings: &[(String, Vec<PartitionBound>, Vec<PartitionBound>)],
) -> Option<RangeRefusal> {
    let (o, column) = cmp_bounds(lower, upper);
    if o != Ordering::Less {
        return Some(RangeRefusal::Empty { column });
    }
    let holder = siblings.iter().find(|(_, lo, hi)| {
        cmp_bounds(lo, lower).0 != Ordering::Greater && cmp_bounds(lower, hi).0 == Ordering::Less
    });
    if let Some((name, lo, _)) = holder {
        let (o, col) = cmp_bounds(lower, lo);
        return Some(RangeRefusal::Overlaps {
            with: name.clone(),
            upper: false,
            column: if o == Ordering::Equal { 0 } else { col },
        });
    }
    let next = (siblings.iter())
        .filter(|(_, lo, _)| cmp_bounds(lo, lower).0 == Ordering::Greater)
        .min_by(|a, b| cmp_bounds(&a.1, &b.1).0)?;
    let (o, column) = cmp_bounds(upper, &next.1);
    (o == Ordering::Greater).then(|| RangeRefusal::Overlaps {
        with: next.0.clone(),
        upper: true,
        column,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use PartitionBound::{Int, MaxValue, MinValue};

    fn sib(
        name: &str,
        lo: &[PartitionBound],
        hi: &[PartitionBound],
    ) -> (String, Vec<PartitionBound>, Vec<PartitionBound>) {
        (name.into(), lo.to_vec(), hi.to_vec())
    }

    #[test]
    fn bounds_order_column_by_column_and_stop_at_an_infinity() {
        assert_eq!(
            cmp_bounds(&[Int(1), Int(5)], &[Int(1), Int(9)]),
            (Ordering::Less, 1)
        );
        assert_eq!(
            cmp_bounds(&[Int(2), MinValue], &[Int(1), Int(9)]),
            (Ordering::Greater, 0)
        );
        assert_eq!(
            cmp_bounds(&[Int(2), MinValue], &[Int(2), MinValue]),
            (Ordering::Equal, 1)
        );
        assert_eq!(
            cmp_bounds(&[Int(2), Int(3)], &[Int(2), Int(3)]),
            (Ordering::Equal, 1)
        );
        assert_eq!(
            cmp_bounds(&[Int(2), MaxValue], &[Int(2), Int(3)]),
            (Ordering::Greater, 1)
        );
    }

    #[test]
    fn a_range_holds_the_keys_from_its_lower_bound_up_to_its_upper() {
        let (lo, hi) = ([Int(1), Int(10)], [Int(2), Int(5)]);
        let holds = |a, b| range_holds(&lo, &hi, &[Value::Int(a), Value::Int(b)]);
        assert!(holds(1, 10) && holds(1, 1000) && holds(2, 4));
        assert!(!holds(1, 9) && !holds(2, 5));
        assert!(!range_holds(&lo, &hi, &[Value::Null, Value::Int(20)]));
        let (lo, hi) = ([Int(2), MinValue], [Int(3), MinValue]);
        assert!(range_holds(
            &lo,
            &hi,
            &[Value::Int(2), Value::Int(i32::MIN)]
        ));
        assert!(!range_holds(
            &lo,
            &hi,
            &[Value::Int(3), Value::Int(i32::MIN)]
        ));
    }

    #[test]
    fn a_new_range_is_refused_where_it_meets_a_sibling() {
        let sibs = [sib("m1", &[Int(1), Int(1)], &[Int(1), Int(10)])];
        let refuse = |lo: &[PartitionBound], hi: &[PartitionBound]| check_new_range(lo, hi, &sibs);
        let over = |upper, column| {
            Some(RangeRefusal::Overlaps {
                with: "m1".into(),
                upper,
                column,
            })
        };
        assert_eq!(
            refuse(&[Int(1), Int(5)], &[Int(1), Int(20)]),
            over(false, 1)
        );
        assert_eq!(refuse(&[Int(1), Int(1)], &[Int(1), Int(2)]), over(false, 0));
        assert_eq!(refuse(&[Int(0), Int(0)], &[Int(1), Int(2)]), over(true, 1));
        assert_eq!(refuse(&[Int(0), Int(0)], &[Int(1), Int(1)]), None);
        assert_eq!(refuse(&[Int(1), Int(10)], &[Int(2), Int(0)]), None);
        assert_eq!(
            refuse(&[Int(1), Int(3)], &[Int(1), Int(3)]),
            Some(RangeRefusal::Empty { column: 1 })
        );
        assert_eq!(
            refuse(&[Int(5), MinValue], &[Int(5), MinValue]),
            Some(RangeRefusal::Empty { column: 1 })
        );
    }
}
