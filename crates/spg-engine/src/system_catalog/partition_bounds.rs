//! A partition's bound and a partitioned table's key as PostgreSQL 18.6
//! prints them: `pg_get_expr(relpartbound, oid)`, which pg_dump replays,
//! and `pg_get_partkeydef(oid)`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, DataType, PartitionBound, PartitionKind, PartitionRole};

use super::relation_key_for_oid;

/// How an instant of a timestamptz bound is written: in UTC where a
/// catalog stores it, in the session's zone and DateStyle where it is shown.
pub(crate) type Instant<'a> = &'a dyn Fn(i64) -> String;

/// An instant as the session shows a timestamptz: its zone's offset at
/// that instant, in its DateStyle.
pub(crate) fn shown_at(us: i64, ctx: &crate::eval::EvalContext<'_>) -> String {
    let abbr = ctx.session_tz_abbrev_at(us);
    let off = ctx.session_tz_offset_at(us);
    crate::eval::format_timestamptz_tz(us, &ctx.render_style, off, abbr.as_deref())
}

/// One bound value in PostgreSQL's literal form. A temporal bound may be
/// held as an instant, so the key column's type decides the spelling; an
/// integer prints bare unless it is negative, a bigint and a smallint are
/// always quoted.
pub(crate) fn partition_bound_sql(
    b: &PartitionBound,
    key: Option<DataType>,
    at: Instant,
) -> String {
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
            _ => alloc::format!("'{}'", at(*us)),
        },
        B::Int(n) if *n < 0 => alloc::format!("'{n}'"),
        B::Int(n) => alloc::format!("{n}"),
        B::BigInt(n) => alloc::format!("'{n}'"),
        B::SmallInt(n) => alloc::format!("'{n}'"),
        B::Date(d) => alloc::format!("'{}'", crate::eval::format_date(*d)),
        B::Text(s) => alloc::format!("'{}'", s.replace('\'', "''")),
        B::Null => String::from("NULL"),
        B::Value(v) => value_bound_sql(v),
    }
}

/// A value-held bound as PostgreSQL writes the constant: a numeric that
/// cannot be read as an integer and a boolean bare, every other quoted.
pub(crate) fn value_bound_sql(v: &spg_storage::Value<'_>) -> String {
    let text = crate::eval::value_to_text(v);
    let bare = match v {
        spg_storage::Value::Bool(_) => true,
        spg_storage::Value::Numeric { .. } | spg_storage::Value::NumericBig(_) => {
            text.starts_with(|c: char| c.is_ascii_digit()) && text.contains(['e', 'E', '.'])
        }
        _ => false,
    };
    if bare {
        text
    } else {
        alloc::format!("'{}'", text.replace('\'', "''"))
    }
}

/// A RANGE bound's values, one per key column, comma-separated, in UTC.
pub(crate) fn range_bound_list_sql(bounds: &[PartitionBound], types: &[DataType]) -> String {
    range_bound_list_sql_at(bounds, types, &crate::eval::format_timestamptz)
}

/// A RANGE bound's values, one per key column, comma-separated.
fn range_bound_list_sql_at(bounds: &[PartitionBound], types: &[DataType], at: Instant) -> String {
    let items: Vec<String> = (bounds.iter().enumerate())
        .map(|(i, b)| partition_bound_sql(b, types.get(i).copied(), at))
        .collect();
    items.join(", ")
}

/// The types of `parent`'s key columns, in key order.
pub(crate) fn key_types(cat: &Catalog, parent: &str) -> Vec<DataType> {
    let Some(t) = crate::partition::keyed(cat, parent) else {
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
pub(crate) fn relpartbound_text(
    cat: &Catalog,
    role: &PartitionRole,
    at: Instant,
) -> Option<String> {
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
                range_bound_list_sql_at(lower, &types, at),
                range_bound_list_sql_at(upper, &types, at)
            )
        }
        PartitionRole::List {
            parent_name,
            values,
        } => {
            let key = key_types(cat, parent_name).first().copied();
            let items: Vec<String> = values
                .iter()
                .map(|v| partition_bound_sql(v, key, at))
                .collect();
            alloc::format!("FOR VALUES IN ({})", items.join(", "))
        }
        PartitionRole::Hash {
            modulus, remainder, ..
        } => alloc::format!("FOR VALUES WITH (modulus {modulus}, remainder {remainder})"),
        PartitionRole::Default { .. } => String::from("DEFAULT"),
    })
}

/// `pg_get_expr(relpartbound, oid)` of the partition `oid` as the session
/// shows it; `None` for anything else.
pub(crate) fn relpartbound_shown(
    cat: &Catalog,
    oid: i64,
    ctx: &crate::eval::EvalContext<'_>,
) -> Option<String> {
    let t = cat.get_by_key(&relation_key_for_oid(cat, oid)?)?;
    relpartbound_text(cat, t.schema().partition_role.as_ref()?, &|us| {
        shown_at(us, ctx)
    })
}

/// `pg_get_partition_constraintdef(oid)` as the session shows it.
pub(crate) fn partition_constraint_shown(
    cat: &Catalog,
    oid: i64,
    ctx: &crate::eval::EvalContext<'_>,
) -> Option<String> {
    super::partition_constraint_def(cat, oid, &|us| shown_at(us, ctx))
}

/// `pg_get_partkeydef(oid)`: `RANGE (a, b)` and the like; `None` when the
/// oid names no partitioned table.
pub(crate) fn partkey_def_text(cat: &Catalog, oid: i64) -> Option<String> {
    let t = cat.get_by_key(&relation_key_for_oid(cat, oid)?)?;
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

impl crate::Engine {
    /// A RANGE bound's values as the session shows them, for a message.
    pub(crate) fn range_bounds_shown(
        &self,
        bounds: &[PartitionBound],
        types: &[DataType],
    ) -> String {
        let ctx = self.ev_ctx(&[], None);
        range_bound_list_sql_at(bounds, types, &|us| shown_at(us, &ctx))
    }
}
