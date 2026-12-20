//! Merging a table's small cold segments into one.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::vec::Vec;

use crate::persistent_btree::PersistentBTreeMap;
use crate::posting::PostingList;
use crate::segment::encode_segment_as;
use crate::{Catalog, IndexKey, IndexKind, RowLocator, StorageError, index_key_as_u64};

/// What [`Catalog::compact_cold_segments`] did.
///
/// With a `merged_segment_id` the catalog has already changed: the merged
/// segment is loaded, the sources are tombstoned and the index's cold
/// locators point at it. The caller still has to write
/// `merged_segment_bytes` where its other segments are and replace the
/// sources by it in the list its next checkpoint stores; until then the
/// merged rows exist in memory only. Without one the catalog is unchanged.
#[derive(Debug, Clone, Default)]
pub struct CompactReport {
    /// Source segment ids that were merged + tombstoned.
    pub sources: Vec<u32>,
    /// Id allocated for the merged segment. `None` on no-op.
    pub merged_segment_id: Option<u32>,
    /// Encoded merged-segment bytes (empty on no-op).
    pub merged_segment_bytes: Vec<u8>,
    /// Number of rows that landed in the merged segment.
    pub merged_rows: usize,
    /// `Σ source.num_rows − merged_rows`: rows no locator referenced any
    /// more, dropped by the merge.
    pub deleted_rows_pruned: usize,
    /// `Σ source.bytes() − merged.bytes()`, never negative: what the merge
    /// reclaims on disk once the source files go.
    pub bytes_reclaimed_estimate: u64,
    /// Why a group of this index's segments could not be merged, in a pass
    /// over several. The catalog is unchanged by it.
    pub failed: Option<StorageError>,
}

impl Catalog {
    /// Merge the cold segments on `(table, index)` smaller than
    /// `target_segment_bytes` that share the oldest header version with at
    /// least two of them; see [`Self::compact_cold_segments_of_version`].
    /// Without such a version nothing changes (`None`).
    ///
    /// # Errors
    /// `Corrupt` for a missing table or index, a non-BTree index, a key not
    /// u64-coercible, or a locator whose segment does not hold its key. The
    /// catalog is then unchanged.
    pub fn compact_cold_segments(
        &mut self,
        table_name: &str,
        index_name: &str,
        target_segment_bytes: u64,
    ) -> Result<CompactReport, StorageError> {
        let map = self.cold_index(table_name, index_name)?;
        match self.mergeable_groups(map, target_segment_bytes).pop_first() {
            Some((_, sources)) => self.merge_segments(table_name, index_name, &sources),
            None => Ok(CompactReport::default()),
        }
    }

    /// The header versions, oldest first, of which `(table, index)` has at
    /// least two cold segments smaller than `target_segment_bytes`; none for
    /// an index that has no cold tier.
    #[must_use]
    pub fn mergeable_cold_versions(
        &self,
        table_name: &str,
        index_name: &str,
        target_segment_bytes: u64,
    ) -> Vec<u8> {
        self.cold_index(table_name, index_name)
            .map(|map| self.mergeable_groups(map, target_segment_bytes))
            .map_or_else(|_| Vec::new(), |groups| groups.into_keys().collect())
    }

    /// Merge every cold segment on `(table, index)` smaller than
    /// `target_segment_bytes` whose [`crate::OwnedSegment::codec_version`] is
    /// `version` into one new segment of that version, repoint the index's
    /// Cold locators at it and tombstone the sources; rows no locator
    /// references are dropped. Row bodies are copied byte for byte: nothing
    /// in a body tells which schema it was written under, so none is decoded.
    /// Fewer than two such segments change nothing (`None`).
    ///
    /// # Errors
    /// As [`Self::compact_cold_segments`].
    pub fn compact_cold_segments_of_version(
        &mut self,
        table_name: &str,
        index_name: &str,
        target_segment_bytes: u64,
        version: u8,
    ) -> Result<CompactReport, StorageError> {
        let map = self.cold_index(table_name, index_name)?;
        match self
            .mergeable_groups(map, target_segment_bytes)
            .remove(&version)
        {
            Some(sources) => self.merge_segments(table_name, index_name, &sources),
            None => Ok(CompactReport::default()),
        }
    }

    /// `sources`, at least two live segments of one version, merged into one.
    /// Every mutation follows the read-only gather.
    fn merge_segments(
        &mut self,
        table_name: &str,
        index_name: &str,
        sources: &BTreeSet<u32>,
    ) -> Result<CompactReport, StorageError> {
        let map = self.cold_index(table_name, index_name)?;
        let rows = self.gather(index_name, map, sources)?;
        let (mut source_rows, mut source_bytes, mut page_bytes) = (0, 0, 0);
        let mut magic = [0; 8];
        for seg in sources.iter().filter_map(|id| self.cold_segment(*id)) {
            source_rows += seg.meta().num_rows as usize;
            source_bytes += seg.bytes().len() as u64;
            // a row fits a page of the merged segment as it fitted its
            // source's: a V1 segment with a jumbo page does not load
            page_bytes = page_bytes.max(seg.meta().page_size_bytes);
            magic.copy_from_slice(&seg.bytes()[..8]);
        }
        let merged_rows = rows.len();
        let (bytes, _meta) = encode_segment_as(magic, rows.into_iter(), 0.01, page_bytes)
            .map_err(|e| StorageError::Corrupt(format!("compact_cold_segments: encode: {e}")))?;
        let merged = self
            .load_segment_bytes(bytes.clone())
            .map_err(|e| StorageError::Corrupt(format!("compact_cold_segments: load: {e}")))?;
        self.repoint_cold_locators(table_name, index_name, sources, merged);
        for &id in sources {
            self.tombstone_segment(id)?;
        }
        Ok(CompactReport {
            sources: sources.iter().copied().collect(),
            merged_segment_id: Some(merged),
            merged_rows,
            deleted_rows_pruned: source_rows.saturating_sub(merged_rows),
            bytes_reclaimed_estimate: source_bytes.saturating_sub(bytes.len() as u64),
            merged_segment_bytes: bytes,
            failed: None,
        })
    }

    fn cold_index(
        &self,
        table_name: &str,
        index_name: &str,
    ) -> Result<&PersistentBTreeMap<IndexKey, PostingList>, StorageError> {
        let t = self.get(table_name).ok_or_else(|| {
            StorageError::Corrupt(format!(
                "compact_cold_segments: table {table_name:?} not found"
            ))
        })?;
        let idx = t
            .indices
            .iter()
            .find(|i| i.name == index_name)
            .ok_or_else(|| {
                StorageError::Corrupt(format!(
                    "compact_cold_segments: index {index_name:?} not found on {table_name:?}"
                ))
            })?;
        let IndexKind::BTree(map) = &idx.kind else {
            return Err(StorageError::Corrupt(format!(
                "compact_cold_segments: index {index_name:?} is not BTree; \
                 compaction applies only to BTree cold-tier indices"
            )));
        };
        Ok(map)
    }

    /// The live segments `map` references that are smaller than `target`
    /// bytes, by header version, where there are at least two.
    fn mergeable_groups(
        &self,
        map: &PersistentBTreeMap<IndexKey, PostingList>,
        target: u64,
    ) -> BTreeMap<u8, BTreeSet<u32>> {
        let mut ids: BTreeSet<u32> = BTreeSet::new();
        for (_key, locators) in map.iter() {
            for loc in locators {
                if let RowLocator::Cold { segment_id, .. } = loc {
                    ids.insert(*segment_id);
                }
            }
        }
        let mut groups: BTreeMap<u8, BTreeSet<u32>> = BTreeMap::new();
        for id in ids {
            if let Some(s) = self.cold_segment(id)
                && (s.bytes().len() as u64) < target
            {
                groups.entry(s.codec_version()).or_default().insert(id);
            }
        }
        groups.retain(|_, ids| ids.len() >= 2);
        groups
    }

    /// The body each key has in `sources`, from the first cold locator of the
    /// key that points at one of them.
    fn gather(
        &self,
        index_name: &str,
        map: &PersistentBTreeMap<IndexKey, PostingList>,
        sources: &BTreeSet<u32>,
    ) -> Result<BTreeMap<u64, Vec<u8>>, StorageError> {
        let mut rows = BTreeMap::new();
        for (key, locators) in map.iter() {
            let Some(segment_id) = locators.iter().find_map(|loc| match *loc {
                RowLocator::Cold { segment_id, .. } if sources.contains(&segment_id) => {
                    Some(segment_id)
                }
                _ => None,
            }) else {
                continue;
            };
            let u64_key = index_key_as_u64(key).ok_or_else(|| {
                StorageError::Corrupt(format!(
                    "compact_cold_segments: index {index_name:?} has non-integer Cold key; \
                     cold tier requires IndexKey::Int (Text PK lands in v5.5+)"
                ))
            })?;
            let seg = self.cold_segment(segment_id).expect("a source is live");
            let body = seg.lookup(u64_key).ok_or_else(|| {
                StorageError::Corrupt(format!(
                    "compact_cold_segments: BTree {index_name:?} points key={u64_key} \
                     at segment {segment_id} but the segment lookup missed"
                ))
            })?;
            rows.insert(u64_key, body);
        }
        Ok(rows)
    }

    /// Every cold locator of the index at one of `sources` becomes one at `merged`.
    fn repoint_cold_locators(
        &mut self,
        table_name: &str,
        index_name: &str,
        sources: &BTreeSet<u32>,
        merged: u32,
    ) {
        let table = self.get_mut(table_name).expect("checked by cold_index");
        table.forget_cold_keys();
        let idx = table.indices.iter_mut().find(|i| i.name == index_name);
        let IndexKind::BTree(map) = &mut idx.expect("checked by cold_index").kind else {
            unreachable!("checked by cold_index");
        };
        let is_source = |loc: &RowLocator| matches!(loc, RowLocator::Cold { segment_id, .. } if sources.contains(segment_id));
        let moved: Vec<(IndexKey, PostingList)> = map
            .iter()
            .filter(|(_, locators)| locators.iter().any(is_source))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (key, locators) in moved {
            let mut new_locs = PostingList::new();
            for loc in &locators {
                if !is_source(loc) {
                    new_locs.push(*loc);
                    continue;
                }
                let replacement = RowLocator::Cold {
                    segment_id: merged,
                    page_offset: 0,
                };
                if !new_locs.contains(replacement) {
                    new_locs.push(replacement);
                }
            }
            map.insert_mut(key, new_locs);
        }
    }
}
