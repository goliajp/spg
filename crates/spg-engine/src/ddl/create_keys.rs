//! The keys a CREATE TABLE declares, as PostgreSQL 18.6 settles them: two
//! over the same columns in the same order, with the same NULLS treatment
//! and timing, are one constraint, a PRIMARY KEY if either is, under the
//! name written first; the rest keep apart, an unnamed one past the names
//! before it (`t_a_key`, `t_a_key1`). MySQL keeps every key it is given.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, UniquenessConstraint};

use super::truncate_ident;

pub(super) fn settle_pg_keys(
    keys: Vec<UniquenessConstraint>,
    table: &str,
    columns: &[ColumnSchema],
) -> Vec<UniquenessConstraint> {
    let mut kept: Vec<UniquenessConstraint> = Vec::new();
    for key in keys {
        let same = kept.iter_mut().find(|k| {
            k.columns == key.columns
                && k.nulls_not_distinct == key.nulls_not_distinct
                && (k.deferrable, k.initially_deferred) == (key.deferrable, key.initially_deferred)
        });
        match same {
            Some(k) => {
                k.is_primary_key |= key.is_primary_key;
                if k.name.is_none() {
                    k.name = key.name;
                }
            }
            None => kept.push(key),
        }
    }
    let rel = spg_storage::shown_relname(table);
    let mut taken: Vec<String> = Vec::new();
    for key in &mut kept {
        if key.is_primary_key || key.name.is_some() {
            taken.push(
                key.name
                    .clone()
                    .unwrap_or_else(|| alloc::format!("{rel}_pkey")),
            );
            continue;
        }
        let cols: Vec<&str> = (key.columns.iter())
            .map(|&p| columns.get(p).map_or("", |c| c.name.as_str()))
            .collect();
        let mut base = alloc::format!("{rel}_{}_key", cols.join("_"));
        truncate_ident(&mut base);
        let mut cand = base.clone();
        let mut n = 1u32;
        while taken.contains(&cand) {
            cand = alloc::format!("{base}{n}");
            truncate_ident(&mut cand);
            n += 1;
        }
        if cand != base {
            key.name = Some(cand.clone());
        }
        taken.push(cand);
    }
    kept
}

/// The `INCLUDE (…)` column names of a primary key or unique constraint.
pub(super) fn include_of(tc: &spg_sql::ast::TableConstraint) -> Vec<String> {
    match tc {
        spg_sql::ast::TableConstraint::PrimaryKey { include, .. }
        | spg_sql::ast::TableConstraint::Unique { include, .. } => include.clone(),
        _ => Vec::new(),
    }
}

/// Those names as positions among `columns`, refused as a key column is when missing.
pub(super) fn include_positions(
    names: &[String],
    columns: &[ColumnSchema],
) -> Result<Vec<usize>, crate::EngineError> {
    names
        .iter()
        .map(|n| {
            columns.iter().position(|c| c.name == *n).ok_or_else(|| {
                crate::EngineError::Unsupported(alloc::format!(
                    "column \"{n}\" named in key does not exist"
                ))
            })
        })
        .collect()
}
