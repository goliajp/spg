//! Multirange set algebra: union, intersection and difference, each
//! returning a canonical span list.

use super::*;

pub(crate) fn multirange_union(
    kind: spg_storage::RangeKind,
    a: &[spg_storage::RangeSpan],
    b: &[spg_storage::RangeSpan],
) -> alloc::vec::Vec<spg_storage::RangeSpan> {
    let mut all: alloc::vec::Vec<spg_storage::RangeSpan> = a.to_vec();
    all.extend_from_slice(b);
    normalize_multirange_spans(kind, &all)
}

pub(crate) fn multirange_intersection(
    kind: spg_storage::RangeKind,
    a: &[spg_storage::RangeSpan],
    b: &[spg_storage::RangeSpan],
) -> alloc::vec::Vec<spg_storage::RangeSpan> {
    let mut out: alloc::vec::Vec<spg_storage::RangeSpan> = alloc::vec::Vec::new();
    for x in a {
        for y in b {
            if let Value::Range {
                lower,
                upper,
                lower_inc,
                upper_inc,
                empty,
                ..
            } = range_intersect(span_parts(kind, x), span_parts(kind, y))
            {
                if !empty {
                    out.push(spg_storage::RangeSpan {
                        lower,
                        upper,
                        lower_inc,
                        upper_inc,
                        empty: false,
                    });
                }
            }
        }
    }
    normalize_multirange_spans(kind, &out)
}

pub(crate) fn multirange_difference(
    kind: spg_storage::RangeKind,
    a: &[spg_storage::RangeSpan],
    b: &[spg_storage::RangeSpan],
) -> alloc::vec::Vec<spg_storage::RangeSpan> {
    // Subtract every b-span from every surviving a-fragment. A cut can
    // split a fragment in two: [frag.lower, cut.lower) + (cut.upper,
    // frag.upper] — expressed through the bound flips.
    let mut frags: alloc::vec::Vec<spg_storage::RangeSpan> = a.to_vec();
    for cut in b {
        let mut next: alloc::vec::Vec<spg_storage::RangeSpan> = alloc::vec::Vec::new();
        for f in frags {
            // No overlap -> keep whole.
            let inter = range_intersect(span_parts(kind, &f), span_parts(kind, cut));
            let overlap = matches!(&inter, Value::Range { empty: false, .. });
            if !overlap {
                next.push(f);
                continue;
            }
            let Value::Range {
                lower: il,
                upper: iu,
                lower_inc: ili,
                upper_inc: iui,
                ..
            } = inter
            else {
                next.push(f);
                continue;
            };
            // Left remainder: [f.lower, inter.lower)
            let left = spg_storage::RangeSpan {
                lower: f.lower.clone(),
                upper: il.clone(),
                lower_inc: f.lower_inc,
                upper_inc: !ili,
                empty: false,
            };
            if span_nonempty(kind, &left) {
                next.push(left);
            }
            // Right remainder: (inter.upper, f.upper]
            let right = spg_storage::RangeSpan {
                lower: iu.clone(),
                upper: f.upper.clone(),
                lower_inc: !iui,
                upper_inc: f.upper_inc,
                empty: false,
            };
            if span_nonempty(kind, &right) {
                next.push(right);
            }
        }
        frags = next;
    }
    normalize_multirange_spans(kind, &frags)
}

/// A span is non-empty when lower < upper, or lower == upper with both
/// bounds inclusive; open bounds (None) are infinite.
fn span_nonempty(kind: spg_storage::RangeKind, s: &spg_storage::RangeSpan) -> bool {
    let _text = crate::stmt_ranges::enter(kind);
    match (&s.lower, &s.upper) {
        (Some(l), Some(u)) => match bound_cmp(l, u) {
            core::cmp::Ordering::Less => true,
            core::cmp::Ordering::Equal => s.lower_inc && s.upper_inc,
            core::cmp::Ordering::Greater => false,
        },
        _ => true,
    }
}
