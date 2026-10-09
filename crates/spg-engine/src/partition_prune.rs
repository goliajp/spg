//! Which partitions a statement over a partitioned table reads: the
//! children whose bounds its WHERE leaves possible, and through a child
//! that is partitioned in turn, that child's own, down to the leaves.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{Catalog, PartitionRole};

/// The leaf partitions under `parent` that rows matching `where_` can be
/// in; `None` when `parent` is not partitioned.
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
    let schema = cat.get(parent)?.schema();
    let Some(PartitionRole::Parent {
        key_column_positions,
        ..
    }) = schema.partitioned_as()
    else {
        return None;
    };
    let key = &schema.columns[*key_column_positions.first().unwrap_or(&0)].name;
    let (lo, hi) = where_.map_or((None, None), |e| crate::select::extract_key_range(e, key));
    let eq = where_.and_then(|e| crate::select::extract_key_eq_value(e, key));
    let mut kept = Vec::new();
    let mut default_child = None;
    for name in crate::partition::children_of_parent(cat, parent) {
        let Some(child) = cat.get(&name) else {
            continue;
        };
        let keep = match &child.schema().partition_role {
            Some(PartitionRole::Range { lower, upper, .. }) => {
                crate::select::range_satisfies_filter(lower, upper, lo.as_ref(), hi.as_ref())
            }
            Some(PartitionRole::List { values, .. }) => eq
                .as_ref()
                .is_none_or(|v| values.iter().any(|b| b.equals_value(v))),
            Some(PartitionRole::Hash {
                modulus, remainder, ..
            }) => eq.as_ref().is_none_or(|v| {
                crate::partition::pg_compatible_hash(v).rem_euclid(u64::from(*modulus))
                    == u64::from(*remainder)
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
    if let Some(d) = default_child
        && (kept.is_empty() || eq.is_none())
    {
        kept.push(d);
    }
    Some(kept)
}
