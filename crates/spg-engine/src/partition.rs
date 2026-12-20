//! v7.37.6-B(sentori Epic 2 P0)— declarative partition helpers.
//!
//! Shared between `ddl.rs`(CREATE TABLE parent / child, CREATE INDEX
//! fan-out, DROP TABLE parent guard), `dml.rs`(INSERT routing), and
//! `select.rs`(planner pruning). The catalog stores partition
//! metadata on `TableSchema.partition_role`; this module provides the
//! engine-side primitives that read it and act on it.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{Catalog, PartitionBound, PartitionRole, Table, Value};

use crate::EngineError;
use crate::conversions::literal_expr_to_value;

pub(crate) mod attach_columns;
mod bound_spec;
mod bound_values;
mod hash_moduli;
mod keys;
mod pg_hash;
pub(crate) mod range_bounds;
pub(crate) mod route;

pub(crate) use bound_spec::raised;
pub(crate) use keys::{hash_child_holds, hash_role, key_as_column, key_value_of};
pub(crate) use keys::{refuse_misplaced_rows, role_holds};
pub(crate) use pg_hash::pg_compatible_hash;

/// Whether the relation keyed `key` is a partition or an inheritance parent
/// (only children record the latter).
pub(crate) fn has_children(catalog: &Catalog, key: &str) -> bool {
    is_partition_parent(catalog, key) || has_inheritance_children(catalog, key)
}

/// Does the relation keyed `key` have INHERITANCE children? Unlike a partitioned
/// table's, the parent holds rows, an INSERT into it does not route, and
/// dropping it without CASCADE is refused.
pub(crate) fn has_inheritance_children(catalog: &Catalog, key: &str) -> bool {
    children_of_parent(catalog, key).iter().any(|c| {
        catalog.get_by_key(c).is_some_and(|t| {
            matches!(
                t.schema().partition_role,
                Some(PartitionRole::Inherits { .. })
            )
        })
    })
}

/// Every table below an inheritance parent, each once (a table with two
/// parents in the tree is reached twice), level by level: PG's order.
pub(crate) fn inheritance_descendants(catalog: &Catalog, parent: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut level = children_of_parent(catalog, parent);
    while !level.is_empty() {
        let mut next = Vec::new();
        for t in level {
            if !out.contains(&t) {
                next.extend(children_of_parent(catalog, &t));
                out.push(t);
            }
        }
        level = next;
    }
    out
}

/// The tables an UPDATE or DELETE on `table` visits: a partitioned
/// table's partitions, or an inheritance parent then its descendants.
pub(crate) fn fanout_members(catalog: &Catalog, table: &str, inheritance: bool) -> Vec<String> {
    if !inheritance {
        return children_of_parent(catalog, table);
    }
    let mut members = alloc::vec![String::from(table)];
    members.extend(inheritance_descendants(catalog, table));
    members
}

/// The table keyed `key`: a key in `public` is a bare name, which a lookup
/// by name takes to a namesake earlier on the search path.
pub(crate) fn keyed<'c>(catalog: &'c Catalog, key: &str) -> Option<&'c Table> {
    catalog
        .get_by_key(&catalog.in_this_database(key))
        .or_else(|| catalog.get(key))
}

/// Whether the table keyed `key` is partitioned.
pub(crate) fn is_partition_parent(catalog: &Catalog, key: &str) -> bool {
    keyed(catalog, key).is_some_and(|t| t.schema().partitioned_as().is_some())
}

/// [`has_children`] of the relation a FROM item names.
pub(crate) fn ref_has_children(catalog: &Catalog, t: &spg_sql::ast::TableRef) -> bool {
    catalog
        .get_written(&t.name, t.qualified)
        .is_some_and(|r| has_children(catalog, &r.schema().name))
}

/// The key of the table an UPDATE or DELETE names, when it reaches that
/// table's children too, and whether those are inheritance ones.
pub(crate) fn fanned_out(
    catalog: &Catalog,
    written: &str,
    qualified: bool,
) -> Option<(String, bool)> {
    let t = catalog.get_written(written, qualified)?;
    let key = &t.schema().name;
    let partitioned = t.schema().partitioned_as().is_some();
    (partitioned || has_inheritance_children(catalog, key)).then(|| (key.clone(), !partitioned))
}

/// The columns the table keyed `key` is partitioned by.
pub(crate) fn key_columns(catalog: &Catalog, key: &str) -> Vec<String> {
    let schema = keyed(catalog, key).map(|t| t.schema());
    match schema.and_then(|s| Some((s, s.partitioned_as()?))) {
        Some((
            s,
            PartitionRole::Parent {
                key_column_positions,
                ..
            },
        )) => (key_column_positions.iter())
            .filter_map(|&p| s.columns.get(p).map(|c| c.name.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

/// The key of the partitioned table a write names, when it is one.
pub(crate) fn parent_key(catalog: &Catalog, written: &str, qualified: bool) -> Option<String> {
    let s = catalog.get_written(written, qualified)?.schema();
    s.partitioned_as().map(|_| s.name.clone())
}

/// Every child of `parent`, in catalog insertion order.
pub(crate) fn children_of_parent(catalog: &Catalog, parent: &str) -> Vec<String> {
    // each table as stored, not cloned and resolved back (1.9% of sentori's
    // ingest); a child stores its parent's key, a created database's included
    let parent = catalog.in_this_database(parent);
    let is = |p: &str| p == parent.as_ref();
    let mut out = Vec::new();
    for t in catalog.iter_tables() {
        let name = &t.schema().name;
        match &t.schema().partition_role {
            Some(PartitionRole::Range { parent_name, .. })
            | Some(PartitionRole::Default { parent_name })
            | Some(PartitionRole::List { parent_name, .. })
            | Some(PartitionRole::Hash { parent_name, .. })
                if is(parent_name) =>
            {
                out.push(name.clone());
            }
            // an inheritance child is a child of each parent it names
            Some(PartitionRole::Inherits { parent_names })
                if parent_names.iter().any(|p| is(p)) =>
            {
                out.push(name.clone());
            }
            _ => {}
        }
    }
    out
}

/// Evaluate a `PARTITION OF … FOR VALUES FROM (expr) TO (expr)`
/// boundary: `MINVALUE` / `MAXVALUE`, or a literal of the key's type.
pub(crate) fn evaluate_partition_bound(
    expr: Expr,
    textual: bool,
) -> Result<PartitionBound, EngineError> {
    if let Expr::FunctionCall { name, args, .. } = &expr
        && args.is_empty()
    {
        let upper = name.to_ascii_uppercase();
        if upper == "MINVALUE" {
            return Ok(PartitionBound::MinValue);
        }
        if upper == "MAXVALUE" {
            return Ok(PartitionBound::MaxValue);
        }
    }
    let value = literal_expr_to_value(expr)?;
    match value {
        // TIMESTAMP and TIMESTAMPTZ share `Value::Timestamp(i64)` —
        // they only differ via `DataType` at the column level.
        Value::Timestamp(micros) => Ok(PartitionBound::TimestampTz(micros)),
        Value::Date(days) => Ok(PartitionBound::Date(days)),
        Value::BigInt(n) => Ok(PartitionBound::BigInt(n)),
        Value::Int(n) => Ok(PartitionBound::Int(n)),
        Value::SmallInt(n) => Ok(PartitionBound::SmallInt(n)),
        Value::Null => Ok(PartitionBound::Null),
        // a text key's bound is text, whatever it reads as
        Value::Text(s) if textual => Ok(PartitionBound::Text(s.into_owned())),
        Value::Text(s) => {
            // Text literal: ambiguous — could be a TIMESTAMPTZ
            // string-folded literal (Range tail), or a literal TEXT
            // value (LIST tail). Try TIMESTAMPTZ parse first; if it
            // fails, fall through to TEXT membership.
            match crate::eval::parse_timestamp_literal(&s) {
                Some(micros) => Ok(PartitionBound::TimestampTz(micros)),
                None => Ok(PartitionBound::Text(s.into_owned())),
            }
        }
        other => Err(EngineError::Unsupported(format!(
            "PARTITION OF: bound must be a typed literal or \
             MINVALUE/MAXVALUE, got {other:?}"
        ))),
    }
}

/// Whether a key column of type `ty` holds text bounds.
/// A key type whose bounds are held as values and ordered as the type orders.
pub(crate) fn valued_kind(ty: spg_storage::DataType) -> bool {
    use spg_storage::DataType as D;
    matches!(
        ty,
        D::Numeric { .. } | D::Uuid | D::Bool | D::Float | D::Real | D::Char(_)
    )
}

pub(crate) fn bound_text_kind(ty: spg_storage::DataType) -> bool {
    use spg_storage::DataType as D;
    matches!(ty, D::Text | D::Varchar(_) | D::Char(_))
}

/// The i64 an ordered bound compares by, a date as its midnight's
/// microseconds; `None` for the sentinels and text.
fn bound_i64(b: &PartitionBound) -> Option<i64> {
    match b {
        PartitionBound::TimestampTz(m) => Some(*m),
        PartitionBound::BigInt(n) => Some(*n),
        PartitionBound::Int(n) => Some(i64::from(*n)),
        PartitionBound::SmallInt(n) => Some(i64::from(*n)),
        PartitionBound::Date(d) => Some(i64::from(*d).saturating_mul(86_400_000_000)),
        PartitionBound::MinValue
        | PartitionBound::MaxValue
        | PartitionBound::Text(_)
        | PartitionBound::Null
        | PartitionBound::Value(_) => None,
    }
}

/// A routed row's key as a range bound, as `evaluate_partition_bound` maps literals.
pub(crate) fn value_to_bound(v: &spg_storage::Value) -> Option<PartitionBound> {
    use spg_storage::Value;
    match v {
        Value::Timestamp(m) => Some(PartitionBound::TimestampTz(*m)),
        Value::BigInt(n) => Some(PartitionBound::BigInt(*n)),
        Value::Int(n) => Some(PartitionBound::Int(*n)),
        Value::SmallInt(n) => Some(PartitionBound::SmallInt(*n)),
        Value::Date(d) => Some(PartitionBound::Date(*d)),
        Value::ZeroDate => Some(PartitionBound::Date(i32::MIN + 1)),
        Value::ZeroTimestamp => Some(PartitionBound::TimestampTz(i64::MIN + 1)),
        Value::Text(s) => match crate::eval::parse_timestamp_literal(s) {
            Some(m) => Some(PartitionBound::TimestampTz(m)),
            None => Some(PartitionBound::Text(s.clone().into_owned())),
        },
        Value::Numeric { .. }
        | Value::NumericBig(_)
        | Value::Uuid(_)
        | Value::Bool(_)
        | Value::Float(_)
        | Value::Real(_) => Some(PartitionBound::Value(v.clone().into_owned())),
        _ => None,
    }
}

/// Two key values as their type orders them; a char(n) value without the
/// blanks that pad it, as a constant compared with it is written unpadded.
fn valued_cmp(a: &spg_storage::Value<'_>, b: &spg_storage::Value<'_>) -> core::cmp::Ordering {
    use spg_storage::Value::{BpChar, Text};
    match (a, b) {
        (BpChar(x) | Text(x), BpChar(y) | Text(y)) => {
            x.trim_end_matches(' ').cmp(y.trim_end_matches(' '))
        }
        _ => crate::orderby::value_cmp(a, b),
    }
}

/// Whether a LIST bound takes the key `v`: a value bound by its type's equality.
pub(crate) fn list_holds(b: &PartitionBound, v: &spg_storage::Value<'_>) -> bool {
    match b {
        PartitionBound::Value(x) if !v.is_null() => valued_cmp(x, v) == core::cmp::Ordering::Equal,
        // a bound is kept as INTEGER or BIGINT whatever integer type the key is
        PartitionBound::SmallInt(_) | PartitionBound::Int(_) | PartitionBound::BigInt(_) => {
            let n = match v {
                spg_storage::Value::SmallInt(n) => i64::from(*n),
                spg_storage::Value::Int(n) => i64::from(*n),
                spg_storage::Value::BigInt(n) => *n,
                _ => return false,
            };
            bound_i64(b) == Some(n)
        }
        _ => b.equals_value(v),
    }
}

pub(crate) fn bound_cmp(a: &PartitionBound, b: &PartitionBound) -> core::cmp::Ordering {
    use PartitionBound::{MaxValue, MinValue, Text};
    use core::cmp::Ordering;
    match (a, b) {
        (MinValue, MinValue) | (MaxValue, MaxValue) => Ordering::Equal,
        (MinValue, _) => Ordering::Less,
        (_, MinValue) => Ordering::Greater,
        (MaxValue, _) => Ordering::Greater,
        (_, MaxValue) => Ordering::Less,
        // v7.37 D.45 — TEXT bounds order lexicographically; every other
        // ordered variant (int-family / DATE / TIMESTAMPTZ) shares the i64
        // space via `bound_i64`.
        (Text(x), Text(y)) => x.cmp(y),
        (PartitionBound::Value(x), PartitionBound::Value(y)) => valued_cmp(x, y),
        _ => match (bound_i64(a), bound_i64(b)) {
            (Some(x), Some(y)) => x.cmp(&y),
            // Genuinely incomparable (e.g. TEXT vs numeric) — conservative
            // Equal keeps overlap detection from spuriously separating them.
            _ => Ordering::Equal,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PartitionBound::{MaxValue, MinValue, TimestampTz};

    /// MINVALUE / MAXVALUE behave as ±∞ sentinels against finite
    /// TIMESTAMPTZ literals; equality-with-self stays Equal.
    #[test]
    fn bound_cmp_min_max_sentinels() {
        use core::cmp::Ordering;
        assert_eq!(bound_cmp(&MinValue, &MinValue), Ordering::Equal);
        assert_eq!(bound_cmp(&MaxValue, &MaxValue), Ordering::Equal);
        assert_eq!(bound_cmp(&MinValue, &TimestampTz(0)), Ordering::Less);
        assert_eq!(bound_cmp(&TimestampTz(0), &MaxValue), Ordering::Less);
        assert_eq!(
            bound_cmp(&TimestampTz(100), &TimestampTz(99)),
            Ordering::Greater
        );
    }
}
