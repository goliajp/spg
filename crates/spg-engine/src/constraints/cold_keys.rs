//! Keys held by rows of the cold tier. Such a row is in the index it was
//! frozen through and in no other, and no scan of the hot rows meets it.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{
    Catalog, ColdKeyMap, ForeignKeyConstraint, Index, IndexKey, Row, RowLocator, Table, Value,
};

use super::{fk_restrict_message, unique_violation};
use crate::EngineError;

mod map;

/// A row of the cold tier: the index that files it, its key there, the
/// segment that holds it, and its values.
pub(crate) struct ColdRow {
    pub(crate) index: String,
    pub(crate) key: IndexKey,
    pub(crate) segment: u32,
    pub(crate) row: Row<'static>,
}

/// The cold rows `index` files, under `key` only when there is one.
pub(crate) fn cold_rows_in(
    catalog: &Catalog,
    table: &Table,
    index: &Index,
    key: Option<&IndexKey>,
) -> Vec<ColdRow> {
    let name = table.schema().name.as_str();
    let mut out = Vec::new();
    let mut take = |key: &IndexKey, locators: &spg_storage::posting::PostingList| {
        for loc in locators {
            if let RowLocator::Cold { segment_id, .. } = *loc
                && let Some(row) = catalog.resolve_cold_locator(name, segment_id, key)
            {
                crate::cost_counters::add_cold_key_reads(1);
                let (index, key) = (index.name.clone(), key.clone());
                out.push(ColdRow {
                    index,
                    key,
                    segment: segment_id,
                    row,
                });
            }
        }
    };
    match key {
        Some(key) => take(key, index.lookup_eq(key)),
        None => {
            for (key, locators) in index.iter_asc() {
                take(key, locators);
            }
        }
    }
    out
}

/// The cold rows of `table` by the primary key they hold. A row is looked
/// up in an index on a key column; one filed under another column through
/// the table's map of them (see [`map`]). `None` for a table without cold
/// rows or without a primary key.
pub(crate) struct ColdKeys<'a> {
    catalog: &'a Catalog,
    table: &'a Table,
    pk: Vec<usize>,
    probed: Vec<&'a Index>,
    whole: Vec<&'a Index>,
    map: map::MapRef<'a>,
    /// made when an entry of `map` failed its check
    own: core::cell::OnceCell<ColdKeyMap>,
    /// every row `whole` files, when `map` is incomplete
    read: Option<BTreeMap<String, Vec<ColdRow>>>,
}

impl<'a> ColdKeys<'a> {
    pub(crate) fn of(catalog: &'a Catalog, table: &'a Table) -> Option<Self> {
        if !table.has_cold_rows_fast() {
            return None;
        }
        let schema = table.schema();
        let pk = (schema.uniqueness_constraints.iter()).find(|u| u.is_primary_key)?;
        let pk = pk.columns.clone();
        let (probed, whole): (Vec<&Index>, Vec<&Index>) = table
            .cold_indices()
            .partition(|i| pk.contains(&i.column_position));
        let map = map::map_of(catalog, table, &pk, &whole);
        let read = (!map.get().is_complete()).then(|| {
            let mut read: BTreeMap<String, Vec<ColdRow>> = BTreeMap::new();
            for index in &whole {
                for cold in cold_rows_in(catalog, table, index, None) {
                    read.entry(key_of(&cold.row.values, &pk))
                        .or_default()
                        .push(cold);
                }
            }
            read
        });
        Some(Self {
            catalog,
            table,
            pk,
            probed,
            whole,
            map,
            own: core::cell::OnceCell::new(),
            read,
        })
    }

    /// The primary key's columns.
    pub(crate) fn pk(&self) -> &[usize] {
        &self.pk
    }

    /// Whether every cold row is in the map, so a key it does not file has
    /// no cold row.
    pub(crate) fn complete(&self) -> bool {
        self.read.is_none()
    }

    /// The cold rows whose primary key is the one `row` has.
    pub(crate) fn holding(&self, row: &[Value<'static>]) -> Vec<ColdRow> {
        let want = key_of(row, &self.pk);
        let mut out = Vec::new();
        for index in &self.probed {
            let Some(key) = row
                .get(index.column_position)
                .and_then(IndexKey::from_value)
            else {
                continue;
            };
            let found = cold_rows_in(self.catalog, self.table, index, Some(&key));
            out.extend(
                found
                    .into_iter()
                    .filter(|c| key_of(&c.row.values, &self.pk) == want),
            );
        }
        if let Some(read) = &self.read {
            out.extend(read.get(&want).into_iter().flatten().map(|c| ColdRow {
                index: c.index.clone(),
                key: c.key.clone(),
                segment: c.segment,
                row: c.row.clone(),
            }));
        } else if let Some(key) = self.map.get().key_of(row) {
            // a key of a value no index key is made of is in no complete map
            out.extend(self.filed(&key));
        }
        out
    }

    /// The cold rows under `keys`, one per primary key column in the key's
    /// order, each in the key space of an index on its column; for a
    /// complete map only. They are not checked against the key: the caller
    /// reads each through its WHERE.
    pub(crate) fn pinned(&self, keys: &[IndexKey]) -> Vec<ColdRow> {
        let mut out = Vec::new();
        for index in &self.probed {
            let at = self.pk.iter().position(|&c| c == index.column_position);
            let key = at
                .and_then(|at| keys.get(at))
                .expect("an index on a key column");
            out.extend(cold_rows_in(self.catalog, self.table, index, Some(key)));
        }
        out.extend(self.filed(keys));
        out
    }

    /// The rows the map files under `key`, read from their segments. An
    /// entry the table no longer files as the map says makes this statement
    /// read a map of its own.
    fn filed(&self, key: &[IndexKey]) -> Vec<ColdRow> {
        let map = self.own.get().unwrap_or_else(|| self.map.get());
        let entries = map.get(key);
        let stale = !(entries.iter()).all(|e| map::still_filed(self.table, map, e));
        if stale && self.own.get().is_none() {
            let built = map::build(self.catalog, self.table, &self.pk, &self.whole).0;
            let _ = self.own.set(built);
            return self.filed(key);
        }
        let name = self.table.schema().name.as_str();
        let mut out = Vec::new();
        for e in entries {
            let Some(row) = self.catalog.resolve_cold_locator(name, e.segment, &e.key) else {
                continue;
            };
            crate::cost_counters::add_cold_key_reads(1);
            out.push(ColdRow {
                index: map.indexes[e.index].clone(),
                key: e.key.clone(),
                segment: e.segment,
                row,
            });
        }
        out
    }
}

fn key_of(row: &[Value<'static>], columns: &[usize]) -> String {
    let key: Vec<Value<'static>> = (columns.iter())
        .map(|&c| row.get(c).cloned().unwrap_or(Value::Null))
        .collect();
    crate::aggregate::encode_key(&key)
}

/// Refuses the first of `rows` whose primary key a cold row has, when the
/// key is `checked` now (a deferred one is checked at COMMIT). Releases
/// before 9.2.0 accepted it, and so does replaying their logs.
pub(super) fn refuse_cold_keys<'r>(
    cat: &Catalog,
    key: &str,
    rows: impl Iterator<Item = &'r Vec<Value<'static>>>,
    mysql: bool,
    checked: bool,
) -> Result<(), EngineError> {
    if !checked || crate::replay_mode::older_release() {
        return Ok(());
    }
    let Some(table) = cat.get_by_key(key) else {
        return Ok(());
    };
    let Some(cold) = ColdKeys::of(cat, table) else {
        return Ok(());
    };
    let schema = table.schema();
    let uc = (schema.uniqueness_constraints.iter()).find(|u| u.is_primary_key);
    let uc = uc.expect("ColdKeys::of found one");
    for row in rows {
        if !cold.holding(row).is_empty() {
            let name = crate::system_catalog::pg_unique_conname(table, uc, key);
            let column = |&i: &usize| schema.columns[i].name.clone();
            let names: Vec<_> = uc.columns.iter().map(column).collect();
            let shown: Vec<_> = uc.columns.iter().map(|&i| row[i].clone()).collect();
            return Err(unique_violation(&name, key, &names, &shown, true, mysql));
        }
    }
    Ok(())
}

/// Whether the primary key of `table` is among the keys `uniqueness` checks now.
pub(super) fn primary_checked(uniqueness: &[spg_storage::UniquenessConstraint]) -> bool {
    uniqueness.iter().any(|u| u.is_primary_key)
}

/// Whether the primary key of `table` is checked under `deferred`, the
/// constraints an UPDATE sets aside, by their position.
pub(super) fn primary_checked_under(cat: &Catalog, table: &str, deferred: &[bool]) -> bool {
    let Some(t) = cat.get_by_key(table) else {
        return false;
    };
    let ucs = &t.schema().uniqueness_constraints;
    (ucs.iter().position(|u| u.is_primary_key))
        .is_some_and(|at| !deferred.get(at).copied().unwrap_or(false))
}

/// The deferred primary key of `table`, at COMMIT or `SET CONSTRAINTS …
/// IMMEDIATE`: no live row the transaction wrote, under one of its versions
/// `own`, may have a key a cold row has. A row another transaction wrote
/// was checked when that one committed.
pub(super) fn refuse_cold_keys_of_live_rows(
    cat: &Catalog,
    key: &str,
    mysql: bool,
    (live, own): (&spg_storage::snapshot::Snapshot, &[u64]),
) -> Result<(), EngineError> {
    let Some(t) = cat.get_by_key(key).filter(|t| t.has_cold_rows_fast()) else {
        return Ok(());
    };
    let headers = t.headers();
    let rows: Vec<Vec<Value<'static>>> = (t.rows().iter().enumerate())
        .filter(|(i, _)| {
            t.is_row_visible(*i, live) && headers.get(*i).is_some_and(|h| own.contains(&h.xmin))
        })
        .map(|(_, r)| r.values.clone())
        .collect();
    crate::cost_counters::add_cold_key_commit_rows(rows.len() as u64);
    refuse_cold_keys(cat, key, rows.iter(), mysql, true)
}

/// The refusal of a parent key's removal that a cold row of `child`
/// references. The planners write no cold rows, so an action that would is
/// refused as well, rather than leaving the child orphaned.
pub(super) fn cold_child_refusal(
    cat: &Catalog,
    parent: &str,
    (child, child_name): (&Table, &str),
    fk: &ForeignKeyConstraint,
    parent_key: &[&Value<'_>],
    (action, statement): (spg_storage::FkAction, &str),
) -> EngineError {
    use spg_storage::FkAction::{NoAction, Restrict};
    if matches!(action, NoAction | Restrict) {
        let message = fk_restrict_message(cat, parent, child, child_name, fk, parent_key, action);
        return EngineError::Unsupported(message).on_table(child_name);
    }
    EngineError::Unsupported(alloc::format!(
        "{statement} on {parent:?}: cold-tier child row in {child_name:?} references the parent \
         key; cold-tier mutation by this FK action is not supported. Run COMPACT or move the \
         cold rows back to the hot tier and retry."
    ))
}
