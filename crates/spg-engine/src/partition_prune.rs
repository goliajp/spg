//! Which partitions a statement over a partitioned table reads: the
//! children whose bounds its WHERE leaves possible, and through a child
//! that is partitioned in turn, that child's own, down to the leaves.

mod regions;

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{Catalog, PartitionKind, PartitionRole, TableSchema};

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

/// The children of `parent` whose bounds `where_` leaves possible.
fn kept_children(cat: &Catalog, parent: &str, where_: Option<&Expr>) -> Option<Vec<String>> {
    let schema = cat.get_by_key(parent).or_else(|| cat.get(parent))?.schema();
    let Some(PartitionRole::Parent {
        kind,
        key_column_positions,
        ..
    }) = schema.partitioned_as()
    else {
        return None;
    };
    let children = crate::partition::children_of_parent(cat, parent);
    let role = |n: &String| {
        cat.get_by_key(n)
            .and_then(|t| t.schema().partition_role.clone())
    };
    let default = children
        .iter()
        .find(|n| matches!(role(n), Some(PartitionRole::Default { .. })))
        .cloned();
    if *kind == PartitionKind::Range {
        let ranges: Vec<_> = (children.iter())
            .filter_map(|n| match role(n)? {
                PartitionRole::Range { lower, upper, .. } => Some((n.clone(), lower, upper)),
                _ => None,
            })
            .collect();
        return Some(kept_ranges(
            schema,
            key_column_positions,
            ranges,
            default,
            where_,
        ));
    }
    let key = &schema.columns[key_column_positions[0]].name;
    let eq = where_.and_then(|e| crate::select::extract_key_eq_value(e, key));
    // a HASH child placed by PostgreSQL's hash is decided by every key column
    let all_eq: Option<Vec<spg_storage::Value<'static>>> = where_.and_then(|e| {
        (key_column_positions.iter())
            .map(|p| crate::partition::key_value_of(&schema.columns[*p], e))
            .collect()
    });
    let mut kept = Vec::new();
    for name in &children {
        let keep = match role(name) {
            Some(PartitionRole::List { values, .. }) => eq
                .as_ref()
                .is_none_or(|v| values.iter().any(|b| crate::partition::list_holds(b, v))),
            Some(PartitionRole::Hash {
                modulus,
                remainder,
                pg_placed: true,
                ..
            }) => (all_eq.as_ref())
                .is_none_or(|k| crate::partition::hash_child_holds(true, modulus, remainder, k)),
            Some(PartitionRole::Hash {
                modulus, remainder, ..
            }) => eq.as_ref().is_none_or(|v| {
                crate::partition::hash_child_holds(
                    false,
                    modulus,
                    remainder,
                    core::slice::from_ref(v),
                )
            }),
            _ => false,
        };
        if keep {
            kept.push(name.clone());
        }
    }
    // a DEFAULT child is kept when no other is, or when the key is not fixed
    if let Some(d) = default
        && (kept.is_empty() || eq.is_none())
    {
        kept.push(d);
    }
    Some(kept)
}

type RangeChild = (
    String,
    Vec<spg_storage::PartitionBound>,
    Vec<spg_storage::PartitionBound>,
);

/// A RANGE parent's children `where_` leaves, in the order of their bounds
/// as PostgreSQL lists them, the DEFAULT one last.
fn kept_ranges(
    schema: &TableSchema,
    key_positions: &[usize],
    ranges: Vec<RangeChild>,
    default: Option<String>,
    where_: Option<&Expr>,
) -> Vec<String> {
    let keys = key_positions.iter().map(|p| &schema.columns[*p]);
    let layout = regions::Layout::new(
        &(ranges.iter())
            .map(|(_, lo, hi)| (lo.clone(), hi.clone()))
            .collect::<Vec<_>>(),
        keys.clone().map(|c| c.name.clone()).collect(),
        keys.map(|c| crate::partition::bound_text_kind(c.ty))
            .collect(),
    );
    let (parts, with_default) = layout.kept(where_);
    let mut kept: Vec<String> = parts.into_iter().map(|i| ranges[i].0.clone()).collect();
    if let Some(d) = default.filter(|_| with_default) {
        kept.push(d);
    }
    kept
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
            lower: alloc::vec![PartitionBound::TimestampTz(0)],
            upper: alloc::vec![PartitionBound::TimestampTz(86_400_000_000)],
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
