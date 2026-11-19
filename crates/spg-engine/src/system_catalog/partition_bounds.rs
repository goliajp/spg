//! A partition's bound and a partitioned table's key as PostgreSQL 18.6
//! prints them: `pg_get_expr(relpartbound, oid)`, which pg_dump replays,
//! and `pg_get_partkeydef(oid)`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, DataType, PartitionBound, PartitionKind, PartitionRole};

use super::relation_key_for_oid;

/// One bound value in PostgreSQL's literal form. A temporal bound may be
/// held as an instant, so the key column's type decides the spelling; an
/// integer prints bare unless it is negative, a bigint and a smallint are
/// always quoted.
pub(crate) fn partition_bound_sql(b: &PartitionBound, key: Option<DataType>) -> String {
    use PartitionBound as B;
    match b {
        B::MinValue => String::from("MINVALUE"),
        B::MaxValue => String::from("MAXVALUE"),
        B::TimestampTz(us) => match key {
            Some(DataType::Date) => alloc::format!(
                "'{}'",
                crate::eval::format_date(
                    i32::try_from(us.div_euclid(86_400_000_000)).unwrap_or(i32::MAX)
                )
            ),
            Some(DataType::Timestamp) => {
                alloc::format!("'{}'", crate::eval::format_timestamp(*us))
            }
            _ => alloc::format!("'{}'", crate::eval::format_timestamptz(*us)),
        },
        B::Int(n) if *n < 0 => alloc::format!("'{n}'"),
        B::Int(n) => alloc::format!("{n}"),
        B::BigInt(n) => alloc::format!("'{n}'"),
        B::SmallInt(n) => alloc::format!("'{n}'"),
        B::Date(d) => alloc::format!("'{}'", crate::eval::format_date(*d)),
        B::Text(s) => alloc::format!("'{}'", s.replace('\'', "''")),
        B::Null => String::from("NULL"),
    }
}

/// A RANGE bound's values, one per key column, comma-separated.
pub(crate) fn range_bound_list_sql(bounds: &[PartitionBound], types: &[DataType]) -> String {
    let items: Vec<String> = (bounds.iter().enumerate())
        .map(|(i, b)| partition_bound_sql(b, types.get(i).copied()))
        .collect();
    items.join(", ")
}

/// The types of `parent`'s key columns, in key order.
pub(crate) fn key_types(cat: &Catalog, parent: &str) -> Vec<DataType> {
    let Some(t) = cat.get(parent) else {
        return Vec::new();
    };
    match t.schema().partitioned_as() {
        Some(PartitionRole::Parent {
            key_column_positions,
            ..
        }) => (key_column_positions.iter())
            .filter_map(|p| t.schema().columns.get(*p).map(|c| c.ty))
            .collect(),
        _ => Vec::new(),
    }
}

/// `pg_class.relpartbound` of a partition; `None` for anything else.
pub(crate) fn relpartbound_text(cat: &Catalog, role: &PartitionRole) -> Option<String> {
    Some(match role {
        PartitionRole::Parent { .. } | PartitionRole::Inherits { .. } => return None,
        PartitionRole::Range {
            parent_name,
            lower,
            upper,
        } => {
            let types = key_types(cat, parent_name);
            alloc::format!(
                "FOR VALUES FROM ({}) TO ({})",
                range_bound_list_sql(lower, &types),
                range_bound_list_sql(upper, &types)
            )
        }
        PartitionRole::List {
            parent_name,
            values,
        } => {
            let key = key_types(cat, parent_name).first().copied();
            let items: Vec<String> = values.iter().map(|v| partition_bound_sql(v, key)).collect();
            alloc::format!("FOR VALUES IN ({})", items.join(", "))
        }
        PartitionRole::Hash {
            modulus, remainder, ..
        } => alloc::format!("FOR VALUES WITH (modulus {modulus}, remainder {remainder})"),
        PartitionRole::Default { .. } => String::from("DEFAULT"),
    })
}

/// `pg_get_partkeydef(oid)`: `RANGE (a, b)` and the like; `None` when the
/// oid names no partitioned table.
pub(crate) fn partkey_def_text(cat: &Catalog, oid: i64) -> Option<String> {
    let t = cat.get(&relation_key_for_oid(cat, oid)?)?;
    let PartitionRole::Parent {
        kind,
        key_column_positions,
        ..
    } = t.schema().partitioned_as()?
    else {
        return None;
    };
    let strat = match kind {
        PartitionKind::Range => "RANGE",
        PartitionKind::List => "LIST",
        PartitionKind::Hash => "HASH",
    };
    let cols: Vec<String> = (key_column_positions.iter())
        .filter_map(|p| t.schema().columns.get(*p).map(|c| c.name.clone()))
        .collect();
    Some(alloc::format!("{strat} ({})", cols.join(", ")))
}
