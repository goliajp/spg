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
    let rel = spg_sql::namespace::relname(table);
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
