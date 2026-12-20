//! What a table knows about its rows in the cold tier.

use super::*;

/// A B-tree index's entries and how many of their locators are cold.
pub(crate) type CountedMap = (
    PersistentBTreeMap<IndexKey, crate::posting::PostingList>,
    u64,
);

impl Table {
    /// v6.7.0 — cached count of cold-tier rows. See struct field
    /// docs for the staleness contract.
    #[must_use]
    pub const fn cold_row_count(&self) -> u64 {
        self.cold_row_count
    }

    /// v6.7.0 — overwrite the cached count. Called by the engine's
    /// `analyze_one_table` after walking the indices.
    pub fn set_cold_row_count(&mut self, n: u64) {
        self.cold_row_count = n;
        self.cold_row_count_stale = false;
        self.cold_rows_analyzed = true;
    }

    /// The count a release before 9.2.0 had: none until an ANALYZE since
    /// the table was loaded counted them.
    #[must_use]
    pub const fn cold_row_count_as_910(&self) -> u64 {
        if self.cold_rows_analyzed {
            self.cold_row_count
        } else {
            0
        }
    }

    /// v6.7.0 — mark the cached count as potentially out of date.
    /// Called by freezer / promote / DELETE paths so a subsequent
    /// `spg_statistic` read knows the number may not reflect the
    /// current state.
    pub fn mark_cold_row_count_stale(&mut self) {
        self.cold_row_count_stale = true;
    }

    /// v6.7.0 — report whether the cached count is known to be out
    /// of date. Exposed for completeness; the virtual table surface
    /// returns the cached value regardless.
    #[must_use]
    pub const fn cold_row_count_stale(&self) -> bool {
        self.cold_row_count_stale
    }

    /// v7.36 — O(1) "could this table possibly have cold rows?"
    /// predicate, intended for perf-critical executor hot paths
    /// that just need to skip the cold-tier branch when there's
    /// definitely nothing there. Reads the cached `cold_row_count`:
    ///   - cache fresh + cache == 0 → return false (fast path)
    ///   - cache stale → return true (conservative; the executor
    ///     pays the cold-aware path's `iter_cold_rows_*` cost but
    ///     stays correct)
    ///   - cache fresh + cache > 0 → return true
    /// `count_cold_locators` remains the right call for the EXACT
    /// count (ANALYZE etc.) — its O(N) walk is unsuitable per join
    /// stage.
    #[must_use]
    pub const fn has_cold_rows_fast(&self) -> bool {
        self.cold_row_count_stale || self.cold_row_count > 0
    }

    /// r944 — every BTree index a cold row could have been filed under.
    ///
    /// The freeze writes a row's locator into exactly ONE index
    /// (`register_cold_locators` takes a single index name) and the
    /// freezer picks that index by its own rule, so a reader that guesses
    /// a different one finds nothing. Round 943 is that bug: the freezer
    /// chose the first BTree index over any integer column, the scan
    /// looked at the first index on the primary key's column, and 15
    /// frozen rows of 40 vanished from a plain `SELECT`.
    ///
    /// Union over all of them rather than guessing one. Because each
    /// row's locator exists in exactly one index, the union yields every
    /// row once and needs no visited-set.
    ///
    /// Deliberately NOT filtered to declared-unique indices. Freezing
    /// through an index whose keys repeat is a real limitation —
    /// `resolve_cold_locator` resolves BY KEY and cannot say which of two
    /// rows sharing one was meant — but that limit belongs to the freeze,
    /// which builds the segment keyed that way. Filtering it here only
    /// hides rows that were frozen anyway, which is the bug rather than a
    /// guard against it; the freezer's own tests freeze tables whose
    /// integer index carries no uniqueness constraint.
    pub fn cold_capable_indices(&self) -> impl Iterator<Item = &Index> {
        self.indices
            .iter()
            .filter(|i| matches!(i.kind, IndexKind::BTree(_)))
    }

    /// The indexes of [`Self::cold_capable_indices`] a freeze has filed rows
    /// under since the table was loaded or truncated.
    pub fn cold_indices(&self) -> impl Iterator<Item = &Index> {
        self.cold_capable_indices().filter(|i| i.holds_cold)
    }

    /// Removes every row, hot and cold. Row ids are not reused, so one a
    /// stale reference still names never becomes another row's.
    pub fn truncate(&mut self) {
        if self.has_cold_rows_fast() {
            self.forget_cold_keys();
            for idx in &mut self.indices {
                if let IndexKind::BTree(map) = &mut idx.kind {
                    *map = PersistentBTreeMap::new();
                    idx.holds_cold = false;
                }
            }
            self.set_cold_row_count(0);
        }
        self.truncate_hot();
    }

    /// Removes every hot row: what TRUNCATE did before 9.2.0.
    pub fn truncate_hot(&mut self) {
        self.invalidate_expr_indices();
        self.rows = PersistentVec::new();
        self.headers = PersistentVec::new();
        self.rowids = PersistentVec::new();
        self.hot_bytes = 0;
        self.rebuild_indices();
    }

    /// What [`Self::cold_row_count`] caches: the cold locators of the BTree
    /// index that has most. A freeze files the whole table's under one
    /// index, so this is their number unless freezes went through several.
    /// Reads every locator of every BTree index.
    #[must_use]
    pub fn count_cold_locators(&self) -> u64 {
        let counts = self.indices.iter().filter_map(|idx| match &idx.kind {
            IndexKind::BTree(map) => Some(cold_locators(map)),
            _ => None,
        });
        counts.max().unwrap_or(0)
    }

    /// Adds a `BTree` index whose entries are already known. Cold locators
    /// cannot be rebuilt from `self.rows`, so they have to come in this way.
    /// The table knows afterwards that it has cold rows.
    ///
    /// # Errors
    /// `DuplicateIndex` or `ColumnNotFound`, as [`Self::add_index`].
    pub fn restore_btree_index(
        &mut self,
        name: String,
        column_name: &str,
        map: PersistentBTreeMap<IndexKey, crate::posting::PostingList>,
    ) -> Result<(), StorageError> {
        let cold = cold_locators(&map);
        self.restore_counted_btree_index(name, column_name, map, cold)
    }

    /// [`Self::restore_btree_index`] for a caller that met `cold` cold
    /// locators while it built `map`.
    pub(crate) fn restore_counted_btree_index(
        &mut self,
        name: String,
        column_name: &str,
        map: PersistentBTreeMap<IndexKey, crate::posting::PostingList>,
        cold: u64,
    ) -> Result<(), StorageError> {
        if self.indices.iter().any(|i| i.name == name) {
            return Err(StorageError::DuplicateIndex { name });
        }
        let column_position = self.schema.column_position(column_name).ok_or_else(|| {
            StorageError::ColumnNotFound {
                column: column_name.into(),
            }
        })?;
        self.push_index(Index {
            declared_am: None,
            kind: IndexKind::BTree(map),
            holds_cold: cold > 0,
            ..Index::new_btree(name, column_position)
        });
        self.cold_row_count = self.cold_row_count.max(cold);
        Ok(())
    }
}

impl Catalog {
    /// A release before 9.2.0 logged an UPDATE of a cold row as the hot copy
    /// it made of it and what became of the copy; that it dropped the cold
    /// row is not in the log. `run` has been applied: drop the cold rows it
    /// holds a copy of. Only a copy the run goes on to update or delete is
    /// one: a plain INSERT of a row equal to a cold one is a second row.
    pub(crate) fn retire_promoted(
        &mut self,
        table_name: &str,
        run: &[&RowChange],
    ) -> Result<(), StorageError> {
        let Some(table) = self.get(table_name).filter(|t| t.has_cold_rows_fast()) else {
            return Ok(());
        };
        let table_key = table.schema().name.clone();
        let mut promoted: Vec<(String, IndexKey)> = Vec::new();
        for change in run {
            let RowChange::Insert { row, rowid, .. } = change else {
                continue;
            };
            if !superseded(run, *rowid) {
                continue;
            }
            for idx in table.cold_capable_indices() {
                let Some(key) = IndexKey::from_value(&row.values[idx.column_position]) else {
                    continue;
                };
                let is_copy = idx.lookup_eq(&key).iter().any(|loc| match loc {
                    RowLocator::Cold { segment_id, .. } => {
                        self.resolve_cold_locator(&table_key, *segment_id, &key)
                            .as_ref()
                            == Some(row)
                    }
                    RowLocator::Hot(_) => false,
                });
                if is_copy {
                    promoted.push((idx.name.clone(), key));
                }
            }
        }
        for (index, key) in promoted {
            self.shadow_cold_row(&table_key, &index, &key)?;
        }
        Ok(())
    }
}

impl Table {
    /// Repeats here what a transaction did to the cold rows of `base`, the
    /// table it started from, in `copy`, its version of it: a row it made hot
    /// is made hot here under the same row id, so that what else was done to
    /// it there can be repeated, and one it deleted where it was is deleted.
    /// A cold locator `base` did not have, one a freeze added since, is left.
    pub fn repeat_promotions(&mut self, base: &Table, copy: &Table) -> Result<(), StorageError> {
        if !self.has_cold_rows_fast() {
            return Ok(());
        }
        let here: alloc::collections::BTreeSet<_> = self.rowids.iter().copied().collect();
        let mut retired: Vec<(String, IndexKey, u32)> = Vec::new();
        let mut promoted = crate::TxWriteSet::default();
        for idx in self.cold_capable_indices() {
            let (Some(was), Some(theirs)) =
                (base.index_named(&idx.name), copy.index_named(&idx.name))
            else {
                continue;
            };
            let IndexKind::BTree(map) = &idx.kind else {
                continue;
            };
            for (key, locators) in map.iter() {
                let (was, now) = (was.lookup_eq(key), theirs.lookup_eq(key));
                let gone = (locators.iter())
                    .filter_map(|l| cold_segment(*l))
                    .filter(|s| was.iter().any(|l| cold_segment(*l) == Some(*s)))
                    .filter(|s| !now.iter().any(|l| cold_segment(*l) == Some(*s)));
                let before = retired.len();
                retired.extend(gone.map(|s| (idx.name.clone(), key.clone(), s)));
                if retired.len() == before {
                    continue;
                }
                for at in now.iter().filter_map(|l| l.as_hot()) {
                    let frozen = (copy.headers.get(at))
                        .is_some_and(|h| h.xmin == crate::row_header::XMIN_FROZEN);
                    if let (Some(id), Some(row)) = (copy.rowids.get(at), copy.rows.get(at))
                        && frozen
                        && !here.contains(id)
                        && !promoted.inserted.iter().any(|(had, _)| had == id)
                    {
                        promoted.inserted.push((*id, row.clone()));
                    }
                }
            }
        }
        for (index, key, segment) in &retired {
            self.remove_cold_locator(index, key, *segment)?;
        }
        if !promoted.inserted.is_empty() {
            self.replay_tx_writeset(&promoted, crate::row_header::XMIN_FROZEN);
        }
        Ok(())
    }

    fn index_named(&self, name: &str) -> Option<&Index> {
        self.indices.iter().find(|i| i.name == name)
    }
}

const fn cold_segment(loc: RowLocator) -> Option<u32> {
    match loc {
        RowLocator::Cold { segment_id, .. } => Some(segment_id),
        RowLocator::Hot(_) => None,
    }
}

/// Whether a change of `run` updates or deletes the row it inserted as `id`.
fn superseded(run: &[&RowChange], id: crate::row_header::RowId) -> bool {
    id != crate::row_header::RowId::UNASSIGNED
        && run.iter().any(|change| match change {
            RowChange::Update { rowid, .. } => *rowid == id,
            RowChange::Delete { rowids, .. } | RowChange::Tombstone { rowids, .. } => {
                rowids.contains(&id)
            }
            RowChange::Insert { .. } => false,
        })
}

/// The ids of the rows a replay has so far: those of `loaded` still `live`,
/// then the appended ones.
pub(crate) fn row_ids(
    live: &[bool],
    loaded: &[crate::row_header::RowId],
    appended: &[crate::row_header::RowId],
) -> Vec<crate::row_header::RowId> {
    let loaded = live.iter().zip(loaded).filter(|(live, _)| **live);
    loaded.map(|(_, id)| id).chain(appended).copied().collect()
}

/// The `positions` of a logged delete that still name the row it deleted,
/// in a table whose rows have the ids `there`. Releases before 9.2.0 logged
/// a freeze as a delete, often after the snapshot that already has the rows
/// in the cold tier; what is at their positions then are newer rows.
pub(crate) fn still_hot(
    positions: &[usize],
    rowids: &[crate::row_header::RowId],
    there: &[crate::row_header::RowId],
) -> Vec<usize> {
    let newer = |n: usize, at: usize| match (rowids.get(n), there.get(at)) {
        (Some(id), Some(found)) => *id != crate::row_header::RowId::UNASSIGNED && found > id,
        _ => false,
    };
    let named = positions.iter().enumerate();
    named
        .filter(|(n, at)| !newer(*n, **at))
        .map(|(_, at)| *at)
        .collect()
}

fn cold_locators(map: &PersistentBTreeMap<IndexKey, crate::posting::PostingList>) -> u64 {
    let cold = |locators: &crate::posting::PostingList| {
        locators.iter().filter(|l| l.is_cold()).count() as u64
    };
    map.iter().map(|(_, locators)| cold(locators)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str) -> TableSchema {
        let id = ColumnSchema::new("id", DataType::Int, false);
        TableSchema::new(name, alloc::vec![id])
    }

    /// `cold` with rows 1 to 4, three of them frozen, and `hot` with as many
    /// that are not.
    fn catalog() -> Catalog {
        let mut cat = Catalog::new();
        for name in ["cold", "hot"] {
            cat.create_table(table(name)).unwrap();
            let t = cat.get_mut(name).unwrap();
            for id in 1..=4 {
                t.insert(Row::new(alloc::vec![Value::Int(id)])).unwrap();
            }
            t.add_index("by_id".into(), "id").unwrap();
        }
        cat.freeze_oldest_to_cold("cold", "by_id", 3).unwrap();
        cat
    }

    fn known(cat: &Catalog, name: &str) -> (bool, u64, bool) {
        let t = cat.get(name).unwrap();
        (
            t.has_cold_rows_fast(),
            t.cold_row_count(),
            t.cold_row_count_stale(),
        )
    }

    #[test]
    fn a_loaded_table_knows_its_cold_rows() {
        let loaded = Catalog::deserialize(&catalog().serialize()).unwrap();
        for cat in [&loaded, &loaded.clone()] {
            assert_eq!(known(cat, "cold"), (true, 3, false));
            assert_eq!(known(cat, "hot"), (false, 0, false));
        }
        assert_eq!(loaded.get("cold").unwrap().count_cold_locators(), 3);
    }

    #[test]
    fn a_restored_index_says_what_it_holds() {
        let cat = catalog();
        for (name, cold) in [("cold", 3), ("hot", 0)] {
            let IndexKind::BTree(map) = &cat.get(name).unwrap().indices()[0].kind else {
                panic!("a B-tree");
            };
            let mut t = Table::new(table(name));
            t.restore_btree_index("by_id".into(), "id", map.clone())
                .unwrap();
            assert_eq!(t.cold_row_count(), cold);
        }
    }

    #[test]
    fn truncate_takes_the_cold_rows_too() {
        let mut cat = catalog();
        let t = cat.get_mut("cold").unwrap();
        t.truncate();
        assert_eq!((t.row_count(), t.count_cold_locators()), (0, 0));
        assert_eq!(known(&cat, "cold"), (false, 0, false));
    }

    /// Only ids above the logged one are rows written since.
    #[test]
    fn a_logged_delete_spares_the_rows_written_since() {
        use crate::row_header::RowId;
        let there = [RowId(7), RowId(8)];
        let hot = |ids: &[u64]| {
            let ids: Vec<RowId> = ids.iter().copied().map(RowId).collect();
            still_hot(&[0, 1], &ids, &there)
        };
        assert_eq!(hot(&[1, 2]), [0_usize; 0]);
        assert_eq!(hot(&[7, 8]), [0, 1]);
        assert_eq!(hot(&[1, 8]), [1]);
        // a record from before ids were logged names positions alone
        assert_eq!(hot(&[0, 0]), [0, 1]);
        assert_eq!(hot(&[]), [0, 1]);
    }
}
