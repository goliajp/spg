//! Which partitions a statement over a partitioned table reads: the
//! children whose bounds its WHERE leaves possible, and through a child
//! that is partitioned in turn, that child's own, down to the leaves.

mod regions;

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, FromClause, JoinKind};
use spg_storage::{Catalog, PartitionKind, PartitionRole, TableSchema, shown_relname};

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

/// `where_` with no column but those of item `n` of `from`, which holds the
/// partitioned table `key`: another relation's column can have the key's name.
pub(crate) fn conditions_on(where_: &Expr, from: &FromClause, n: usize, key: &str) -> Expr {
    let t = n
        .checked_sub(1)
        .map_or(&from.primary, |j| &from.joins[j].table);
    let mut own = where_.clone();
    let preserves = |k: JoinKind, side| k == side || k == JoinKind::FullOuter;
    let joined = n.checked_sub(1).map(|j| from.joins[j].kind);
    if joined.is_some_and(|k| preserves(k, JoinKind::Left))
        || (from.joins[n..].iter()).any(|j| preserves(j.kind, JoinKind::Right))
    {
        // the row an outer join makes up has a NULL key in no partition
        let _ = own.for_each_node_mut::<core::convert::Infallible>(
            &mut |e| {
                if matches!(e, Expr::IsNull { .. }) {
                    *e = Expr::Literal(spg_sql::ast::Literal::Bool(true));
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
    }
    crate::dml::view_refs::each_column(&mut own, &mut |c| {
        let names_it = |q: &String| match &t.alias {
            Some(a) => q == a,
            None => q == key || *q == t.name || q == shown_relname(&t.name),
        };
        if !c.qualifier.as_ref().is_none_or(names_it) {
            c.name.clear();
        }
    });
    own
}

/// The children of `parent` whose bounds `where_` leaves possible.
fn kept_children(cat: &Catalog, parent: &str, where_: Option<&Expr>) -> Option<Vec<String>> {
    let schema = crate::partition::keyed(cat, parent)?.schema();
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
    let key = &schema.columns[key_column_positions[0]];
    let eq = where_.and_then(|e| crate::partition::key_value_of(key, e));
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
            // its rows went by the constants they were written with, not by the key
            Some(PartitionRole::Hash { .. }) => true,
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

    /// Partitions made before 9.2 hold each row where the constant it was
    /// written with hashed, a date's as text and a bigint's as an integer.
    /// 9.1.0 put these rows in these partitions; a WHERE finds them however
    /// it writes the key, and a partition takes any row written to it.
    #[test]
    fn rows_placed_by_the_constant_they_were_written_with_are_found() {
        let mut e = crate::Engine::new();
        for (table, ty) in [("od", "date"), ("ob", "bigint")] {
            e.execute(&alloc::format!(
                "CREATE TABLE {table} (k {ty}) PARTITION BY HASH (k)"
            ))
            .unwrap();
            for r in 0..3 {
                let child = alloc::format!("{table}{r}");
                e.execute(&alloc::format!(
                    "CREATE TABLE {child} PARTITION OF {table} FOR VALUES WITH (MODULUS 3, REMAINDER {r})"
                ))
                .unwrap();
                let schema = e.active_catalog_mut().get_mut(&child).unwrap().schema_mut();
                let Some(PartitionRole::Hash { pg_placed, .. }) = &mut schema.partition_role else {
                    panic!("{child}");
                };
                *pg_placed = false;
            }
        }
        for sql in [
            "INSERT INTO od VALUES ('2024-01-01'), ('2024-01-02'), ('2024-01-03'), ('2024-01-04')",
            "INSERT INTO ob VALUES (1), (2), (3), (4), (5), (6)",
        ] {
            e.execute(sql).unwrap();
        }
        let mut count = |from: &str| {
            let sql = alloc::format!("SELECT count(*) FROM {from}");
            match e.execute(&sql).unwrap() {
                crate::QueryResult::Rows { rows, .. } => alloc::format!("{:?}", rows[0].values[0]),
                other => panic!("{other:?}"),
            }
        };
        for (from, want) in [
            ("od0 WHERE k = '2024-01-03'", 1),
            ("od1 WHERE k = '2024-01-02'", 1),
            ("od2 WHERE k IN ('2024-01-01', '2024-01-04')", 2),
            ("ob0 WHERE k IN (2, 5)", 2),
            ("ob1 WHERE k IN (1, 3)", 2),
            ("ob2 WHERE k IN (4, 6)", 2),
            ("od WHERE k = '2024-01-01'", 1),
            ("od WHERE k = date '2024-01-02'", 1),
            ("ob WHERE k = 4.0", 1),
            ("ob WHERE k = 4::bigint", 1),
            ("ob WHERE k = '4'", 1),
        ] {
            assert_eq!(count(from), alloc::format!("BigInt({want})"), "{from}");
        }
        e.execute("INSERT INTO ob0 VALUES (1)").unwrap();
    }
}
