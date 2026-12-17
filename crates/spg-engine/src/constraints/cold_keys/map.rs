//! The map of a table's cold rows by primary key (see
//! [`spg_storage::ColdKeyMap`]): made the first time a statement needs it
//! and kept in the table's handle, or made for one statement only when the
//! handle cannot hold it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, ColdKeyEntry, ColdKeyMap, Index, RowLocator, Table};

/// The map a statement reads: the table's, or one of its own.
pub(super) enum MapRef<'a> {
    Shared(&'a ColdKeyMap),
    Own(ColdKeyMap),
}

impl MapRef<'_> {
    pub(super) fn get(&self) -> &ColdKeyMap {
        match self {
            Self::Shared(m) => m,
            Self::Own(m) => m,
        }
    }
}

/// The map of the cold rows `whole` files, the indexes of `table` that
/// are not on a column of its primary key `pk`.
pub(super) fn map_of<'a>(
    catalog: &Catalog,
    table: &'a Table,
    pk: &[usize],
    whole: &[&Index],
) -> MapRef<'a> {
    let cell = table.cold_key_map();
    if let Some(map) = cell.get() {
        if fits(map, pk, whole) {
            return MapRef::Shared(map);
        }
        return MapRef::Own(build(catalog, table, pk, whole).0);
    }
    let (map, keep) = build(catalog, table, pk, whole);
    if !keep {
        return MapRef::Own(map);
    }
    let map = cell.call_once(|| map);
    if fits(map, pk, whole) {
        MapRef::Shared(map)
    } else {
        MapRef::Own(build(catalog, table, pk, whole).0)
    }
}

/// Whether `map` was made for this primary key and these indexes, a
/// check behind the handle the storage changes on every such change.
fn fits(map: &ColdKeyMap, pk: &[usize], whole: &[&Index]) -> bool {
    map.pk == pk
        && map.indexes.len() == whole.len()
        && (whole.iter().zip(&map.indexes)).all(|(i, name)| i.name == *name)
}

/// Reads every cold row `whole` files. The map can be kept unless a
/// locator names a segment not registered yet, whose rows it leaves out.
pub(super) fn build(
    catalog: &Catalog,
    table: &Table,
    pk: &[usize],
    whole: &[&Index],
) -> (ColdKeyMap, bool) {
    let names: Vec<String> = whole.iter().map(|i| i.name.clone()).collect();
    let mut map = ColdKeyMap::new(pk.to_vec(), names);
    let (name, mut keep, mut read) = (table.schema().name.as_str(), true, 0);
    for (slot, index) in whole.iter().enumerate() {
        for (key, locators) in index.iter_asc() {
            for loc in locators {
                let RowLocator::Cold { segment_id, .. } = *loc else {
                    continue;
                };
                if !catalog.has_cold_segment(segment_id) {
                    keep = false;
                    continue;
                }
                let Some(row) = catalog.resolve_cold_locator(name, segment_id, key) else {
                    continue;
                };
                read += 1;
                let entry = ColdKeyEntry {
                    index: slot,
                    key: key.clone(),
                    segment: segment_id,
                };
                map.insert(&row.values, entry);
            }
        }
    }
    crate::cost_counters::add_cold_key_reads(read);
    (map, keep)
}

/// Whether the index `entry` names still files its row under its key in
/// its segment.
pub(super) fn still_filed(table: &Table, map: &ColdKeyMap, entry: &ColdKeyEntry) -> bool {
    let Some(name) = map.indexes.get(entry.index) else {
        return false;
    };
    let Some(index) = table.indices().iter().find(|i| i.name == *name) else {
        return false;
    };
    (index.lookup_eq(&entry.key).iter())
        .any(|l| matches!(*l, RowLocator::Cold { segment_id, .. } if segment_id == entry.segment))
}
