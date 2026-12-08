//! `pg_get_partition_constraintdef(oid)`: the predicate a partition's
//! bound makes of its key columns, as PostgreSQL 18.6 prints it (psql's
//! `\d+` shows it as "Partition constraint"). A DEFAULT partition's is
//! the negation of what its siblings hold.

use alloc::string::String;
use alloc::vec::Vec;

use core::cmp::Ordering;

use spg_storage::{Catalog, DataType, PartitionBound, PartitionRole};

use super::partition_bounds::{Instant, partition_bound_sql};
use super::{relation_key_for_oid, relation_oid};

/// A key column: as an operand of a comparison, by its own name, and its type.
struct Key<'a> {
    name: String,
    column: String,
    ty: DataType,
    at: Instant<'a>,
}

pub(crate) fn partition_constraint_def(cat: &Catalog, oid: i64, at: Instant) -> Option<String> {
    let key = relation_key_for_oid(cat, oid)?;
    let role = cat.get_by_key(&key)?.schema().partition_role.clone()?;
    let parent = match &role {
        PartitionRole::Range { parent_name, .. }
        | PartitionRole::List { parent_name, .. }
        | PartitionRole::Hash { parent_name, .. }
        | PartitionRole::Default { parent_name } => parent_name.clone(),
        _ => return None,
    };
    let keys = keys_of(cat, &parent, at);
    match &role {
        PartitionRole::Range { lower, upper, .. } => Some(and(range_parts(&keys, lower, upper))),
        PartitionRole::List { values, .. } => Some(list_qual(&keys[0], values)),
        PartitionRole::Hash {
            modulus, remainder, ..
        } => {
            let cols: Vec<&str> = keys.iter().map(|k| k.name.as_str()).collect();
            Some(alloc::format!(
                "satisfies_hash_partition('{}'::oid, {modulus}, {remainder}, {})",
                relation_oid(cat, &parent)?,
                cols.join(", ")
            ))
        }
        PartitionRole::Default { .. } => default_qual(cat, &parent, &key, &keys),
        _ => None,
    }
}

fn keys_of<'a>(cat: &Catalog, parent: &str, at: Instant<'a>) -> Vec<Key<'a>> {
    let Some(t) = crate::partition::keyed(cat, parent) else {
        return Vec::new();
    };
    let Some(PartitionRole::Parent {
        key_column_positions,
        ..
    }) = t.schema().partitioned_as()
    else {
        return Vec::new();
    };
    (key_column_positions.iter())
        .map(|p| {
            let c = &t.schema().columns[*p];
            let name = match c.ty {
                DataType::Varchar(_) => alloc::format!("({})::text", c.name),
                _ => c.name.clone(),
            };
            Key {
                name,
                column: c.name.clone(),
                ty: c.ty,
                at,
            }
        })
        .collect()
}

/// A bound value as a typed constant: a non-negative integer bare, every
/// other value quoted and labelled with its type.
fn constant(b: &PartitionBound, key: &Key) -> String {
    let ty = key.ty;
    // a value-held bound bare where PostgreSQL writes it so, else labelled
    if let PartitionBound::Value(v) = b {
        let shown = super::value_bound_sql(v);
        let name = match ty {
            DataType::Char(0) => String::from("bpchar"),
            DataType::Char(n) => alloc::format!("character({n})"),
            ty => super::pg_data_type_text(ty),
        };
        return if shown.starts_with('\'') {
            alloc::format!("{shown}::{name}")
        } else {
            shown
        };
    }
    let label = match (b, ty) {
        (PartitionBound::Int(n), _) if *n >= 0 => return alloc::format!("{n}"),
        (_, DataType::Int) => String::from("integer"),
        (_, DataType::BigInt) => String::from("bigint"),
        (_, DataType::SmallInt) => String::from("smallint"),
        (_, DataType::Date) => String::from("date"),
        (_, DataType::Timestamp) => String::from("timestamp without time zone"),
        (_, DataType::Timestamptz) => String::from("timestamp with time zone"),
        (_, DataType::Varchar(0)) => String::from("character varying"),
        (_, DataType::Varchar(n)) => alloc::format!("character varying({n})"),
        _ => String::from("text"),
    };
    let quoted = partition_bound_sql(b, Some(ty), key.at);
    let quoted = if quoted.starts_with('\'') {
        quoted
    } else {
        alloc::format!("'{quoted}'")
    };
    alloc::format!("{quoted}::{label}")
}

fn and(parts: Vec<String>) -> String {
    match parts.len() {
        1 => parts.into_iter().next().unwrap_or_default(),
        _ => alloc::format!("({})", parts.join(" AND ")),
    }
}

fn or(parts: Vec<String>) -> String {
    match parts.len() {
        1 => parts.into_iter().next().unwrap_or_default(),
        _ => alloc::format!("({})", parts.join(" OR ")),
    }
}

fn not_nulls(keys: &[Key]) -> Vec<String> {
    keys.iter()
        .map(|k| alloc::format!("({} IS NOT NULL)", k.column))
        .collect()
}

/// Every key column NOT NULL, the columns both bounds fix equal to that
/// value, then what the lower and the upper bound each require from the
/// first column they differ at.
fn range_parts(keys: &[Key], lower: &[PartitionBound], upper: &[PartitionBound]) -> Vec<String> {
    let mut parts = not_nulls(keys);
    let mut i = 0;
    while i < keys.len()
        && !crate::partition::range_bounds::is_infinite(&lower[i])
        && crate::partition::bound_cmp(&lower[i], &upper[i]) == Ordering::Equal
    {
        let k = &keys[i];
        parts.push(alloc::format!("({} = {})", k.name, constant(&lower[i], k)));
        i += 1;
    }
    if i < keys.len() {
        parts.extend(side(keys, lower, i, true));
        parts.extend(side(keys, upper, i, false));
    }
    parts
}

/// What one bound requires from column `j` on: past it on some column,
/// equal on every column before that; on the last finite column, reached
/// too unless an upper bound ends there or a MAXVALUE follows a lower one.
fn side(keys: &[Key], bound: &[PartitionBound], j: usize, lower: bool) -> Option<String> {
    use crate::partition::range_bounds::is_infinite;
    let finite = bound[j..].iter().take_while(|b| !is_infinite(b)).count();
    let last = (j + finite).checked_sub(1).filter(|l| *l >= j)?;
    let max_after = matches!(bound.get(last + 1), Some(PartitionBound::MaxValue));
    let mut disjuncts = Vec::new();
    for m in j..=last {
        let mut conj: Vec<String> = (j..m)
            .map(|e| alloc::format!("({} = {})", keys[e].name, constant(&bound[e], &keys[e])))
            .collect();
        let op = match (lower, m == last, max_after) {
            (true, true, false) => ">=",
            (true, _, _) => ">",
            (false, true, true) => "<=",
            (false, _, _) => "<",
        };
        let k = &keys[m];
        conj.push(alloc::format!(
            "({} {op} {})",
            k.name,
            constant(&bound[m], k)
        ));
        disjuncts.push(and(conj));
    }
    Some(or(disjuncts))
}

fn list_qual(key: &Key, values: &[PartitionBound]) -> String {
    let test = match values {
        [one] => alloc::format!("({} = {})", key.name, constant(one, key)),
        _ => {
            let items: Vec<String> = values.iter().map(|v| constant(v, key)).collect();
            alloc::format!("({} = ANY (ARRAY[{}]))", key.name, items.join(", "))
        }
    };
    alloc::format!("(({} IS NOT NULL) AND {test})", key.column)
}

/// NOT of what the siblings hold together: RANGE siblings in the order of
/// their bounds, LIST siblings' values merged in order. `None` alone.
fn default_qual(cat: &Catalog, parent: &str, me: &str, keys: &[Key]) -> Option<String> {
    let mut ranges: Vec<(Vec<PartitionBound>, Vec<PartitionBound>)> = Vec::new();
    let mut values: Vec<PartitionBound> = Vec::new();
    for c in crate::partition::children_of_parent(cat, parent) {
        match crate::partition::keyed(cat, &c).and_then(|t| t.schema().partition_role.clone()) {
            Some(PartitionRole::Range { lower, upper, .. }) if c != me => {
                ranges.push((lower, upper));
            }
            Some(PartitionRole::List { values: v, .. }) if c != me => values.extend(v),
            _ => {}
        }
    }
    let held = if !ranges.is_empty() {
        ranges.sort_by(|a, b| crate::partition::range_bounds::cmp_bounds(&a.0, &b.0).0);
        let quals = ranges.iter().map(|(lo, hi)| {
            let own: Vec<String> = range_parts(keys, lo, hi).split_off(keys.len());
            if own.is_empty() {
                and(not_nulls(keys))
            } else {
                and(own)
            }
        });
        let mut all = not_nulls(keys);
        all.push(or(quals.collect()));
        and(all)
    } else if !values.is_empty() {
        values.sort_by(crate::partition::bound_cmp);
        list_qual(&keys[0], &values)
    } else {
        return None;
    };
    Some(alloc::format!("(NOT {held})"))
}
