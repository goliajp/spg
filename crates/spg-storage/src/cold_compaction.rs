//! Merging a table's small cold segments into one.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::vec::Vec;

use crate::posting::PostingList;
use crate::{
    Catalog, IndexKey, IndexKind, RowLocator, SEGMENT_PAGE_BYTES, StorageError, TableSchema,
    cold_recode, encode_segment, index_key_as_u64,
};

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
    /// Segments small enough to merge whose rows cannot be carried over
    /// unchanged in meaning. They stay as they are, still referenced.
    pub left_out: Vec<u32>,
    /// Why this index could not be compacted, in a pass over several. The
    /// catalog is unchanged by it.
    pub failed: Option<StorageError>,
}

/// The rows a merged segment will hold.
struct Gathered {
    rows: BTreeMap<u64, Vec<u8>>,
    left_out: BTreeSet<u32>,
}

impl Catalog {
    /// Merge every cold segment on `(table, index)` smaller than
    /// `target_segment_bytes` into one new segment, repoint the index's Cold
    /// locators at it and tombstone the sources; rows no locator references
    /// are dropped. A segment whose rows cannot be carried over faithfully is
    /// left out. Fewer than two others change nothing (`None`). Every
    /// mutation follows the read-only gather.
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
        let (map, schema) = self.cold_index(table_name, index_name)?;
        let mut sources = self.small_segments(map, target_segment_bytes);
        let Gathered { rows, left_out } = if sources.len() < 2 {
            Gathered {
                rows: BTreeMap::new(),
                left_out: BTreeSet::new(),
            }
        } else {
            self.gather(index_name, map, schema, &sources)?
        };
        sources.retain(|id| !left_out.contains(id));
        let left_out = left_out.into_iter().collect();
        if sources.len() < 2 {
            return Ok(CompactReport {
                left_out,
                ..CompactReport::default()
            });
        }
        let (mut source_rows, mut source_bytes) = (0, 0);
        for seg in sources.iter().filter_map(|id| self.cold_segment(*id)) {
            source_rows += seg.meta().num_rows as usize;
            source_bytes += seg.bytes().len() as u64;
        }
        let merged_rows = rows.len();
        let (bytes, _meta) = encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES)
            .map_err(|e| StorageError::Corrupt(format!("compact_cold_segments: encode: {e}")))?;
        let merged = self
            .load_segment_bytes(bytes.clone())
            .map_err(|e| StorageError::Corrupt(format!("compact_cold_segments: load: {e}")))?;
        self.repoint_cold_locators(table_name, index_name, &sources, merged);
        for &id in &sources {
            self.tombstone_segment(id)?;
        }
        Ok(CompactReport {
            sources: sources.into_iter().collect(),
            merged_segment_id: Some(merged),
            merged_rows,
            deleted_rows_pruned: source_rows.saturating_sub(merged_rows),
            bytes_reclaimed_estimate: source_bytes.saturating_sub(bytes.len() as u64),
            merged_segment_bytes: bytes,
            left_out,
            failed: None,
        })
    }

    fn cold_index(
        &self,
        table_name: &str,
        index_name: &str,
    ) -> Result<
        (
            &crate::persistent_btree::PersistentBTreeMap<IndexKey, PostingList>,
            &TableSchema,
        ),
        StorageError,
    > {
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
        Ok((map, &t.schema))
    }

    /// The live segments `map` references that are smaller than `target` bytes.
    fn small_segments(
        &self,
        map: &crate::persistent_btree::PersistentBTreeMap<IndexKey, PostingList>,
        target: u64,
    ) -> BTreeSet<u32> {
        let mut ids: BTreeSet<u32> = BTreeSet::new();
        for (_key, locators) in map.iter() {
            for loc in locators {
                if let RowLocator::Cold { segment_id, .. } = loc {
                    ids.insert(*segment_id);
                }
            }
        }
        ids.retain(|id| {
            self.cold_segment(*id)
                .is_some_and(|s| (s.bytes().len() as u64) < target)
        });
        ids
    }

    /// Every row a cold locator points at in `candidates`, as a new segment
    /// stores it, and the candidates left out: one row that cannot be carried
    /// over leaves its whole segment as it is.
    fn gather(
        &self,
        index_name: &str,
        map: &crate::persistent_btree::PersistentBTreeMap<IndexKey, PostingList>,
        schema: &TableSchema,
        candidates: &BTreeSet<u32>,
    ) -> Result<Gathered, StorageError> {
        let mut left_out: BTreeSet<u32> = candidates
            .iter()
            .copied()
            .filter(|id| {
                self.cold_segment(*id)
                    .is_some_and(|s| cold_recode::numeric_layout_unknown(s, schema))
            })
            .collect();
        let mut found: BTreeMap<u64, Vec<(u32, Vec<u8>)>> = BTreeMap::new();
        for (key, locators) in map.iter() {
            for loc in locators {
                let RowLocator::Cold { segment_id, .. } = *loc else {
                    continue;
                };
                if !candidates.contains(&segment_id) || left_out.contains(&segment_id) {
                    continue;
                }
                let u64_key = index_key_as_u64(key).ok_or_else(|| {
                    StorageError::Corrupt(format!(
                        "compact_cold_segments: index {index_name:?} has non-integer Cold key; \
                         cold tier requires IndexKey::Int (Text PK lands in v5.5+)"
                    ))
                })?;
                let seg = self.cold_segment(segment_id).expect("a candidate is live");
                let payload = seg.lookup(u64_key).ok_or_else(|| {
                    StorageError::Corrupt(format!(
                        "compact_cold_segments: BTree {index_name:?} points key={u64_key} \
                         at segment {segment_id} but the segment lookup missed"
                    ))
                })?;
                match cold_recode::body_for_new_segment(payload, seg, schema) {
                    Some(body) => found.entry(u64_key).or_default().push((segment_id, body)),
                    None => {
                        left_out.insert(segment_id);
                    }
                }
            }
        }
        // a segment may be left out after some of its rows were read; one key
        // resolves to at most one cold payload
        let rows = found
            .into_iter()
            .filter_map(|(key, bodies)| {
                let (_, body) = bodies.into_iter().find(|(id, _)| !left_out.contains(id))?;
                Some((key, body))
            })
            .collect();
        Ok(Gathered { rows, left_out })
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
