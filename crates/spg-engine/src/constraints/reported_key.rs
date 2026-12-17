//! Which broken key a batch of new rows reports. PostgreSQL and MySQL both
//! insert a batch row by row and check each row's keys in turn, so the
//! error names the first row that breaks a key, and of that row's broken
//! keys the first in the order the server checks them: PostgreSQL's by
//! index OID, MySQL's in SHOW INDEX order. A DEFERRABLE key PostgreSQL checks
//! at the end of the statement, or at COMMIT, after every row has passed the
//! others. SPG checks one key over the whole batch at a time, which stays;
//! only once a check has failed is the failure the server would report found
//! here.

use alloc::vec::Vec;

use spg_storage::{Catalog, UniquenessConstraint, Value, snapshot::Snapshot};

use crate::EngineError;

/// The unique keys of `table` over `rows`: its constraints in `uniqueness`
/// and its unique indexes.
pub(crate) fn enforce_unique_keys_inserts(
    cat: &Catalog,
    table: &str,
    uniqueness: &[UniquenessConstraint],
    rows: &[Vec<Value<'static>>],
    mysql: bool,
    live: &Snapshot,
) -> Result<(), EngineError> {
    let every_key = |rows: &[Vec<Value<'static>>]| {
        let checked = super::cold_keys::primary_checked(uniqueness);
        super::cold_keys::refuse_cold_keys(cat, table, rows.iter(), mysql, checked)?;
        super::enforce_uniqueness_inserts(cat, table, uniqueness, rows, mysql, live)?;
        super::enforce_unique_index_inserts(cat, table, rows, mysql, live)
    };
    let Err(first) = every_key(rows) else {
        return Ok(());
    };
    // a DEFERRABLE key is checked once the rows have passed the others
    let now: Vec<_> = uniqueness
        .iter()
        .filter(|u| !u.deferrable)
        .cloned()
        .collect();
    let breaks = |rows: &[Vec<Value<'static>>]| {
        let checked = super::cold_keys::primary_checked(&now);
        super::cold_keys::refuse_cold_keys(cat, table, rows.iter(), mysql, checked).is_err()
            || super::enforce_uniqueness_inserts(cat, table, &now, rows, mysql, live).is_err()
            || super::enforce_unique_index_inserts(cat, table, rows, mysql, live).is_err()
    };
    // the shortest leading run of rows that breaks a key ends at the first row breaking one
    let (mut lo, mut hi) = (1, rows.len());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if breaks(&rows[..mid]) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let run = &rows[..hi];
    let Some(t) = cat.get_by_key(table) else {
        return Err(first);
    };
    let keys = if mysql {
        crate::show::key_order::shown_order(cat, t)
    } else {
        by_oid(cat, table)
    };
    for key in keys {
        match key.backs_constraint {
            Some(at) => {
                let uc = &t.schema().uniqueness_constraints[at];
                if now.contains(uc) {
                    let one = core::slice::from_ref(uc);
                    super::enforce_uniqueness_inserts(cat, table, one, run, mysql, live)?;
                }
            }
            None if key.is_unique && key.is_storage => {
                let only = Some(key.key_name.as_str());
                super::enforce_unique_index_inserts_of(cat, table, run, mysql, live, only)?;
            }
            None => {}
        }
    }
    Err(first)
}

/// [`enforce_unique_keys_inserts`] for an UPDATE's new rows, `planned` in the
/// order they are written; a constraint `deferred` sets aside is not checked.
pub(crate) fn enforce_unique_keys_updates(
    cat: &Catalog,
    table: &str,
    planned: &[(usize, Vec<Value<'static>>)],
    changed: &hashbrown::HashSet<usize>,
    deferred: &[bool],
    mysql: bool,
    live: &Snapshot,
) -> Result<(), EngineError> {
    let check = |keys: &super::UpdateKeys<'_>, rows: &[(usize, Vec<Value<'static>>)]| {
        let rows_now = rows.iter().map(|(_, row)| row);
        let checked = super::cold_keys::primary_checked_under(cat, table, keys.deferred);
        super::cold_keys::refuse_cold_keys(cat, table, rows_now, mysql, checked)?;
        super::enforce_unique_updates_of(cat, table, rows, changed, keys, mysql, live, None)
    };
    let all = super::UpdateKeys {
        deferred,
        indexes: None,
    };
    let Err(first) = check(&all, planned) else {
        return Ok(());
    };
    let Some(t) = cat.get_by_key(table) else {
        return Err(first);
    };
    let constraints = &t.schema().uniqueness_constraints;
    // a DEFERRABLE key is checked once the rows have passed the others
    let later: Vec<bool> = (constraints.iter().enumerate())
        .map(|(i, u)| u.deferrable || deferred.get(i).copied().unwrap_or(false))
        .collect();
    let now = super::UpdateKeys {
        deferred: &later,
        indexes: None,
    };
    let (mut lo, mut hi) = (1, planned.len());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if check(&now, &planned[..mid]).is_err() {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let run = &planned[..hi];
    let keys = if mysql {
        crate::show::key_order::shown_order(cat, t)
    } else {
        by_oid(cat, table)
    };
    let every_set_aside: Vec<bool> = alloc::vec![true; constraints.len()];
    for key in keys {
        match key.backs_constraint {
            Some(at) if !later[at] => {
                let mask: Vec<bool> = (0..constraints.len()).map(|i| i != at).collect();
                check(
                    &super::UpdateKeys {
                        deferred: &mask,
                        indexes: Some(""),
                    },
                    run,
                )?;
            }
            None if key.is_unique && key.is_storage => {
                let only = Some(key.key_name.as_str());
                check(
                    &super::UpdateKeys {
                        deferred: &every_set_aside,
                        indexes: only,
                    },
                    run,
                )?;
            }
            _ => {}
        }
    }
    Err(first)
}

/// PostgreSQL's order: by OID, which is the order the keys were made in
/// until a column type change gave the ones it rebuilt new numbers.
fn by_oid(cat: &Catalog, table: &str) -> Vec<crate::system_catalog::CatalogIndex> {
    let mut keys: Vec<_> = (crate::system_catalog::catalog_indexes(cat).into_iter())
        .filter(|k| k.table == table)
        .collect();
    keys.sort_by_key(|k| k.oid);
    keys
}
