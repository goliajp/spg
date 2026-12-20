//! Making rows of the cold tier hot again, so that a statement can stamp,
//! change or delete them as it does every other row. The body a promoted
//! row had in its segment becomes garbage that compaction reclaims.

use super::*;

impl Catalog {
    /// v5.2.3: shadow a frozen row's index entry. Used by DELETE
    /// when the row to remove lives in a cold-tier segment — the
    /// row body stays in the segment file (becoming garbage) but
    /// every `Cold` locator for `key` on `index_name` is removed
    /// so PK lookups stop returning it.
    ///
    /// `table_name` is the table's `schema().name`.
    /// Returns the number of cold locators retired (0 when the key
    /// has no cold entries — the DELETE fell on a hot row or a
    /// key that was already absent). Errors when the table /
    /// index doesn't exist or the index isn't `BTree`.
    ///
    /// Until cold-segment compaction merges shadowed-heavy segments,
    /// repeated UPDATE/DELETE of cold rows can amplify cold-segment
    /// disk usage by up to 1-2×.
    pub fn shadow_cold_row(
        &mut self,
        table_name: &str,
        index_name: &str,
        key: &IndexKey,
    ) -> Result<usize, StorageError> {
        let t = self.cold_table_mut(table_name).ok_or_else(|| {
            StorageError::Corrupt(format!("shadow_cold_row: table {table_name:?} not found"))
        })?;
        t.remove_cold_locators_for_key(index_name, key)
    }

    /// Makes every cold row `index_name` files under `key` a hot row of the
    /// table filed under `table_name` (its `schema().name`), and takes their
    /// cold locators out. The position the last of them took; `None` when
    /// the key has no cold row there.
    ///
    /// # Errors
    /// `Corrupt` for a missing table, index or segment, a non-BTree index, a
    /// key that is not an integer, or a body the segment does not hold.
    pub fn promote_cold_row(
        &mut self,
        table_name: &str,
        index_name: &str,
        key: &IndexKey,
    ) -> Result<Option<usize>, StorageError> {
        let segments = self.cold_segments_of_key(table_name, index_name, key)?;
        let mut at = None;
        for segment_id in segments {
            at = Some(self.insert_cold_body(table_name, key, segment_id)?);
        }
        if at.is_some() {
            let t = self.cold_table_mut(table_name).expect("found above");
            t.remove_cold_locators_for_key(index_name, key)?;
        }
        Ok(at)
    }

    /// What a release before 9.2.0 did for `key`: the first cold row
    /// `index_name` files under it made hot, every cold locator of the key
    /// taken out. The position it took; `None` when the key has none.
    ///
    /// # Errors
    /// As [`Self::promote_cold_row`].
    pub fn promote_first_cold_row(
        &mut self,
        table_name: &str,
        index_name: &str,
        key: &IndexKey,
    ) -> Result<Option<usize>, StorageError> {
        let segments = self.cold_segments_of_key(table_name, index_name, key)?;
        let Some(&segment_id) = segments.first() else {
            return Ok(None);
        };
        let at = self.insert_cold_body(table_name, key, segment_id)?;
        let t = self.cold_table_mut(table_name).expect("found above");
        t.remove_cold_locators_for_key(index_name, key)?;
        Ok(Some(at))
    }

    /// Makes the cold row of segment `segment_id` that `index_name` files
    /// under `key` a hot row, and takes its cold locator out; other rows
    /// filed under the key stay where they are. The position it took.
    ///
    /// # Errors
    /// As [`Self::promote_cold_row`].
    pub fn promote_cold_locator(
        &mut self,
        table_name: &str,
        index_name: &str,
        key: &IndexKey,
        segment_id: u32,
    ) -> Result<usize, StorageError> {
        self.cold_segments_of_key(table_name, index_name, key)?;
        let at = self.insert_cold_body(table_name, key, segment_id)?;
        let t = self.cold_table_mut(table_name).expect("found above");
        t.remove_cold_locator(index_name, key, segment_id)?;
        Ok(at)
    }

    /// Deletes the cold row of segment `segment_id` that `index_name` files
    /// under `key`, where it is: its locator goes, the other rows filed under
    /// the key stay. How many locators went, 0 or 1.
    ///
    /// # Errors
    /// `Corrupt` for a missing table or index, or a non-BTree index.
    pub fn shadow_cold_locator(
        &mut self,
        table_name: &str,
        index_name: &str,
        key: &IndexKey,
        segment_id: u32,
    ) -> Result<usize, StorageError> {
        let t = self.cold_table_mut(table_name).ok_or_else(|| {
            StorageError::Corrupt(format!(
                "shadow_cold_locator: table {table_name:?} not found"
            ))
        })?;
        t.remove_cold_locator(index_name, key, segment_id)
    }

    /// The segments of the cold locators `index_name` holds under `key`.
    fn cold_segments_of_key(
        &self,
        table_name: &str,
        index_name: &str,
        key: &IndexKey,
    ) -> Result<Vec<u32>, StorageError> {
        let t = self.cold_table(table_name).ok_or_else(|| {
            StorageError::Corrupt(format!("promote_cold_row: table {table_name:?} not found"))
        })?;
        let idx = (t.indices.iter().find(|i| i.name == index_name)).ok_or_else(|| {
            StorageError::Corrupt(format!(
                "promote_cold_row: index {index_name:?} not found on {table_name:?}"
            ))
        })?;
        if !matches!(idx.kind, IndexKind::BTree(_)) {
            return Err(StorageError::Corrupt(format!(
                "promote_cold_row: index {index_name:?} is not a BTree"
            )));
        }
        let segments = idx.lookup_eq(key).iter().filter_map(|loc| match *loc {
            RowLocator::Cold { segment_id, .. } => Some(segment_id),
            RowLocator::Hot(_) => None,
        });
        Ok(segments.collect())
    }

    /// Appends the body segment `segment_id` holds under `key` to the table
    /// as a hot row; the position it took.
    fn insert_cold_body(
        &mut self,
        table_name: &str,
        key: &IndexKey,
        segment_id: u32,
    ) -> Result<usize, StorageError> {
        let u64_key = index_key_as_u64(key).ok_or_else(|| {
            StorageError::Corrupt("promote_cold_row: the cold tier keys rows by integer".into())
        })?;
        let schema = (self
            .cold_table(table_name)
            .expect("found by the caller")
            .schema)
            .clone();
        let seg = (self.cold_segments.get(segment_id as usize))
            .and_then(|s| s.as_ref())
            .ok_or_else(|| {
                StorageError::Corrupt(format!(
                    "promote_cold_row: segment {segment_id} not registered on catalog"
                ))
            })?;
        let payload = seg.lookup(u64_key).ok_or_else(|| {
            StorageError::Corrupt(format!(
                "promote_cold_row: segment {segment_id} holds no row under key {u64_key}"
            ))
        })?;
        let (row, _) = decode_row_body_dense(&payload, &schema, seg.codec_version())?;
        let t = self
            .cold_table_mut(table_name)
            .expect("found by the caller");
        t.insert(row)?;
        Ok(t.rows.len() - 1)
    }
}

impl Table {
    /// Takes out the cold locator `index_name` holds under `key` into
    /// segment `segment_id`; how many went, 0 or 1.
    ///
    /// # Errors
    /// `Corrupt` when the index is missing or not a BTree.
    pub fn remove_cold_locator(
        &mut self,
        index_name: &str,
        key: &IndexKey,
        segment_id: u32,
    ) -> Result<usize, StorageError> {
        self.forget_cold_keys();
        let idx = (self.indices.iter_mut().find(|i| i.name == index_name)).ok_or_else(|| {
            StorageError::Corrupt(format!(
                "remove_cold_locator: index {index_name:?} not found"
            ))
        })?;
        let IndexKind::BTree(map) = &mut idx.kind else {
            return Err(StorageError::Corrupt(format!(
                "remove_cold_locator: index {index_name:?} is not a BTree"
            )));
        };
        let Some(entries) = map.get(key) else {
            return Ok(0);
        };
        let this = |loc: &RowLocator| matches!(loc, RowLocator::Cold { segment_id: s, .. } if *s == segment_id);
        let kept: crate::posting::PostingList =
            entries.iter().copied().filter(|l| !this(l)).collect();
        let removed = entries.len() - kept.len();
        if removed > 0 {
            map.insert_mut(key.clone(), kept);
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ev (kind int, v text)` with an index on `kind`, holding `rows`.
    fn catalog(rows: &[(i32, &str)]) -> Catalog {
        let mut cat = Catalog::new();
        let columns = alloc::vec![
            ColumnSchema::new("kind", DataType::Int, false),
            ColumnSchema::new("v", DataType::Text, false),
        ];
        cat.create_table(TableSchema::new("ev", columns)).unwrap();
        let t = cat.get_mut("ev").unwrap();
        for (kind, v) in rows {
            t.insert(Row::new(alloc::vec![Value::Int(*kind), Value::text(*v)]))
                .unwrap();
        }
        t.add_index("ev_kind".into(), "kind").unwrap();
        cat
    }

    fn rows(t: &Table) -> Vec<String> {
        let mut all: Vec<String> = (t.rows().iter())
            .map(|r| alloc::format!("{:?}", r.values))
            .collect();
        all.sort();
        all
    }

    #[test]
    fn promoting_a_key_moves_every_row_filed_under_it() {
        let mut cat = catalog(&[(5, "x")]);
        cat.freeze_oldest_to_cold("ev", "ev_kind", 1).unwrap();
        let t = cat.get_mut("ev").unwrap();
        for (kind, v) in [(5, "y"), (6, "z")] {
            t.insert(Row::new(alloc::vec![Value::Int(kind), Value::text(v)]))
                .unwrap();
        }
        cat.freeze_oldest_to_cold("ev", "ev_kind", 1).unwrap();
        let five = IndexKey::from_value(&Value::Int(5)).unwrap();
        cat.promote_cold_row("ev", "ev_kind", &five).unwrap();
        let t = cat.get("ev").unwrap();
        assert_eq!(t.count_cold_locators(), 0);
        let want = catalog(&[(5, "x"), (5, "y"), (6, "z")]);
        assert_eq!(rows(t), rows(want.get("ev").unwrap()));
    }

    /// A transaction's copy of a table it started from before a freeze has
    /// the frozen rows hot: they are not rows it made hot.
    #[test]
    fn a_freeze_since_a_transaction_began_is_kept() {
        let mut cat = catalog(&[(1, "a"), (2, "b"), (3, "c")]);
        let base = cat.get("ev").unwrap().clone();
        let mut copy = base.clone();
        copy.insert(Row::new(alloc::vec![Value::Int(9), Value::text("n")]))
            .unwrap();
        cat.freeze_oldest_to_cold("ev", "ev_kind", 2).unwrap();
        let now = cat.get_mut("ev").unwrap();
        now.repeat_promotions(&base, &copy).unwrap();
        assert_eq!(now.count_cold_locators(), 2);
    }

    #[test]
    fn a_row_the_transaction_made_hot_is_made_hot() {
        let mut cat = catalog(&[(1, "a"), (2, "b"), (3, "c")]);
        cat.freeze_oldest_to_cold("ev", "ev_kind", 2).unwrap();
        let base = cat.get("ev").unwrap().clone();
        let mut theirs = cat.clone();
        let one = IndexKey::from_value(&Value::Int(1)).unwrap();
        theirs.promote_cold_row("ev", "ev_kind", &one).unwrap();
        let now = cat.get_mut("ev").unwrap();
        now.repeat_promotions(&base, theirs.get("ev").unwrap())
            .unwrap();
        assert_eq!(now.count_cold_locators(), 1);
        assert_eq!(rows(now), rows(theirs.get("ev").unwrap()));
    }
}
