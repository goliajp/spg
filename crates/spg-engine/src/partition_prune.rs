//! Which partitions a statement over a partitioned table reads: the
//! children whose bounds its WHERE leaves possible, and through a child
//! that is partitioned in turn, that child's own, down to the leaves.

use alloc::string::String;
use alloc::vec::Vec;

use core::cmp::Ordering;

use spg_sql::ast::{BinOp, Expr};
use spg_storage::{Catalog, PartitionBound, PartitionRole};

use crate::partition::bound_cmp;

/// One side of the key range a WHERE allows, reached (`>=`, `<=`, `=`) or not.
#[derive(Debug, Clone)]
struct Limit {
    bound: PartitionBound,
    inclusive: bool,
}

/// The leaf partitions under `parent` rows matching `where_` can be in, if partitioned.
pub(crate) fn kept_leaves(
    cat: &Catalog,
    parent: &str,
    where_: Option<&Expr>,
) -> Option<Vec<String>> {
    let mut leaves = Vec::new();
    for child in kept_children(cat, parent, where_)? {
        match kept_leaves(cat, &child, where_) {
            Some(below) => leaves.extend(below),
            None => leaves.push(child),
        }
    }
    Some(leaves)
}

/// The children of `parent` whose bounds `where_` leaves possible. A
/// DEFAULT child is kept when no other is, or when the key is not fixed
/// by an equality.
fn kept_children(cat: &Catalog, parent: &str, where_: Option<&Expr>) -> Option<Vec<String>> {
    let schema = cat.get_by_key(parent).or_else(|| cat.get(parent))?.schema();
    let Some(PartitionRole::Parent {
        key_column_positions,
        ..
    }) = schema.partitioned_as()
    else {
        return None;
    };
    let key = &schema.columns[*key_column_positions.first().unwrap_or(&0)].name;
    let textual = textual_key(cat, parent);
    let (lo, hi) = where_.map_or((None, None), |e| key_range(e, key, textual));
    let eq = where_.and_then(|e| crate::select::extract_key_eq_value(e, key));
    // a HASH child placed by PostgreSQL's hash is decided by every key column
    let all_eq: Option<Vec<spg_storage::Value<'static>>> = where_.and_then(|e| {
        (key_column_positions.iter())
            .map(|p| crate::partition::key_value_of(&schema.columns[*p], e))
            .collect()
    });
    let mut kept = Vec::new();
    let mut default_child = None;
    for name in crate::partition::children_of_parent(cat, parent) {
        let Some(child) = cat.get(&name) else {
            continue;
        };
        let keep = match &child.schema().partition_role {
            Some(PartitionRole::Range { lower, upper, .. }) => {
                range_can_hold(lower, upper, lo.as_ref(), hi.as_ref())
            }
            Some(PartitionRole::List { values, .. }) => eq
                .as_ref()
                .is_none_or(|v| values.iter().any(|b| b.equals_value(v))),
            Some(PartitionRole::Hash {
                modulus,
                remainder,
                pg_placed: true,
                ..
            }) => (all_eq.as_ref())
                .is_none_or(|k| crate::partition::hash_child_holds(true, *modulus, *remainder, k)),
            Some(PartitionRole::Hash {
                modulus, remainder, ..
            }) => eq.as_ref().is_none_or(|v| {
                crate::partition::hash_child_holds(
                    false,
                    *modulus,
                    *remainder,
                    core::slice::from_ref(v),
                )
            }),
            Some(PartitionRole::Default { .. }) => {
                default_child = Some(name);
                continue;
            }
            _ => false,
        };
        if keep {
            kept.push(name);
        }
    }
    // range partitions in the order of their bounds, as PG lists them
    let lower = |n: &String| match cat.get(n).and_then(|t| t.schema().partition_role.clone()) {
        Some(PartitionRole::Range { lower, .. }) => Some(lower),
        _ => None,
    };
    kept.sort_by(|a, b| match (lower(a), lower(b)) {
        (Some(x), Some(y)) if comparable(&x, &y) => bound_cmp(&x, &y),
        _ => Ordering::Equal,
    });
    if let Some(d) = default_child
        && (kept.is_empty() || eq.is_none())
    {
        kept.push(d);
    }
    Some(kept)
}

/// The range an AND chain of `key <op> literal` comparisons allows the
/// key; anything else in the WHERE leaves its side open.
fn key_range(expr: &Expr, key: &str, textual: bool) -> (Option<Limit>, Option<Limit>) {
    let (mut lo, mut hi) = (None, None);
    let mut stack = alloc::vec![expr];
    while let Some(e) = stack.pop() {
        let Expr::Binary { lhs, op, rhs } = e else {
            continue;
        };
        if *op == BinOp::And {
            stack.push(lhs);
            stack.push(rhs);
            continue;
        }
        let is_key = |e: &Expr| matches!(e, Expr::Column(c) if c.name.eq_ignore_ascii_case(key));
        let (lit, op) = if is_key(lhs) {
            (rhs.as_ref(), *op)
        } else if is_key(rhs) {
            let flipped = match op {
                BinOp::Lt => BinOp::Gt,
                BinOp::LtEq => BinOp::GtEq,
                BinOp::Gt => BinOp::Lt,
                BinOp::GtEq => BinOp::LtEq,
                other => *other,
            };
            (lhs.as_ref(), flipped)
        } else {
            continue;
        };
        // a text key compares as text, whatever its literal reads as
        let Some(bound) = crate::conversions::literal_expr_to_value(lit.clone())
            .ok()
            .and_then(|v| match v {
                spg_storage::Value::Text(s) if textual => {
                    Some(PartitionBound::Text(s.into_owned()))
                }
                v => crate::partition::value_to_bound(&v),
            })
        else {
            continue;
        };
        let limit = |inclusive| Limit {
            bound: bound.clone(),
            inclusive,
        };
        match op {
            BinOp::Eq => {
                tighten(&mut lo, limit(true), Ordering::Greater);
                tighten(&mut hi, limit(true), Ordering::Less);
            }
            BinOp::GtEq => tighten(&mut lo, limit(true), Ordering::Greater),
            BinOp::Gt => tighten(&mut lo, limit(false), Ordering::Greater),
            BinOp::LtEq => tighten(&mut hi, limit(true), Ordering::Less),
            BinOp::Lt => tighten(&mut hi, limit(false), Ordering::Less),
            _ => {}
        }
    }
    (lo, hi)
}

/// Keep the narrower of `slot` and `new`, or the exclusive one of two equal bounds.
fn tighten(slot: &mut Option<Limit>, new: Limit, narrower: Ordering) {
    let replace = match slot {
        None => true,
        Some(cur) => match bound_cmp(&new.bound, &cur.bound) {
            Ordering::Equal => cur.inclusive && !new.inclusive,
            o => o == narrower,
        },
    };
    if replace {
        *slot = Some(new);
    }
}

/// Whether two bounds order against each other: text against text, the
/// numeric and temporal kinds against each other, and the infinite ones
/// against anything.
fn comparable(a: &PartitionBound, b: &PartitionBound) -> bool {
    use PartitionBound::{MaxValue, MinValue, Text};
    let infinite = |x: &PartitionBound| matches!(x, MinValue | MaxValue);
    infinite(a) || infinite(b) || matches!(a, Text(_)) == matches!(b, Text(_))
}

/// Whether `[lower, upper)` can hold a key within `lo` and `hi`; incomparable ones can.
fn range_can_hold(
    lower: &PartitionBound,
    upper: &PartitionBound,
    lo: Option<&Limit>,
    hi: Option<&Limit>,
) -> bool {
    let below = lo.is_some_and(|lo| {
        comparable(upper, &lo.bound) && bound_cmp(upper, &lo.bound) != Ordering::Greater
    });
    let above = hi.is_some_and(|hi| {
        comparable(lower, &hi.bound)
            && match bound_cmp(lower, &hi.bound) {
                Ordering::Greater => true,
                Ordering::Equal => !hi.inclusive,
                Ordering::Less => false,
            }
    });
    !below && !above
}

/// Whether `parent` is partitioned on a text column.
pub(crate) fn textual_key(cat: &spg_storage::Catalog, parent: &str) -> bool {
    let Some(t) = cat.get_by_key(parent).or_else(|| cat.get(parent)) else {
        return false;
    };
    let Some(PartitionRole::Parent {
        key_column_positions,
        ..
    }) = t.schema().partitioned_as()
    else {
        return false;
    };
    key_column_positions
        .first()
        .and_then(|p| t.schema().columns.get(*p))
        .is_some_and(|c| {
            matches!(
                c.ty,
                spg_storage::DataType::Text
                    | spg_storage::DataType::Varchar(_)
                    | spg_storage::DataType::Char(_)
            )
        })
}

/// Whether a key falls in `[lower, upper)`, read as the bounds' own kind:
/// text against text bounds, else as [`value_to_bound`] reads it.
pub(crate) fn key_in_range(
    key: &spg_storage::Value,
    lower: &PartitionBound,
    upper: &PartitionBound,
) -> bool {
    let like = if matches!(lower, PartitionBound::MinValue) {
        upper
    } else {
        lower
    };
    let bound = match (like, key) {
        (PartitionBound::Text(_), spg_storage::Value::Text(s)) => {
            Some(PartitionBound::Text(String::from(s.as_ref())))
        }
        _ => crate::partition::value_to_bound(key),
    };
    bound.is_some_and(|b| crate::partition::value_in_range(&b, lower, upper))
}

#[cfg(test)]
mod tests {
    use spg_storage::{
        Catalog, ColumnSchema, DataType, PartitionBound, PartitionKind, PartitionRole, TableSchema,
    };

    /// An image written before text keys had text bounds holds a
    /// timestamp bound on a text key; a text literal cannot be ordered
    /// against it, so the partition is read rather than pruned.
    #[test]
    fn a_bound_of_another_kind_keeps_its_partition() {
        let mut cat = Catalog::new();
        let col = || alloc::vec![ColumnSchema::new("s", DataType::Text, true)];
        let mut parent = TableSchema::new("p", col());
        parent.partition_role = Some(PartitionRole::Parent {
            kind: PartitionKind::Range,
            key_column_positions: alloc::vec![0],
            index_template_sources: alloc::vec::Vec::new(),
        });
        cat.create_table(parent).unwrap();
        let mut child = TableSchema::new("p1", col());
        child.partition_role = Some(PartitionRole::Range {
            parent_name: "p".into(),
            lower: PartitionBound::TimestampTz(0),
            upper: PartitionBound::TimestampTz(86_400_000_000),
        });
        cat.create_table(child).unwrap();
        for w in ["s >= 'm'", "s < 'm'"] {
            let e = spg_sql::parser::parse_expression(w).unwrap();
            assert_eq!(
                super::kept_leaves(&cat, "p", Some(&e)),
                Some(alloc::vec!["p1".into()]),
                "{w}"
            );
        }
    }
}
