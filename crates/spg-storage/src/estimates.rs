//! Relation size estimates — `pg_class.relpages` / `reltuples` — and the
//! resident-size meter they are measured with.
//!
//! An estimate is what the last ANALYZE, VACUUM or index build measured,
//! not what the relation holds now: PostgreSQL answers `-1` tuples for a
//! table nothing has measured yet, and keeps the old figure through any
//! number of inserts and deletes until something measures again.

use super::*;

/// One relation's measured size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RelSize {
    pub pages: i32,
    /// `-1` when never measured.
    pub tuples: f32,
}

impl RelSize {
    pub const UNMEASURED: Self = Self {
        pages: 0,
        tuples: -1.0,
    };

    /// Whole 8 KiB pages for `bytes`, the unit `relpages` is read in.
    #[must_use]
    pub fn pages_for(bytes: u64) -> i32 {
        i32::try_from(bytes.div_ceil(8192)).unwrap_or(i32::MAX)
    }
}

impl Default for RelSize {
    fn default() -> Self {
        Self::UNMEASURED
    }
}

/// A table's estimate and those of its indexes, keyed by index name so an
/// estimate survives the renumbering a concurrent commit can give OIDs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RelEstimates {
    pub heap: RelSize,
    pub indexes: BTreeMap<String, RelSize>,
}

impl Table {
    #[must_use]
    pub fn estimates(&self) -> &RelEstimates {
        &self.estimates
    }

    pub fn estimates_mut(&mut self) -> &mut RelEstimates {
        &mut self.estimates
    }

    /// When this table was last analyzed and vacuumed by the daemon, for
    /// pg_stat_user_tables (`(last_autovacuum_us, last_analyze_us)`).
    #[must_use]
    pub fn maintenance_stamps(&self) -> (Option<i64>, Option<i64>) {
        (self.last_autovacuum_us, self.last_analyze_us)
    }

    pub fn stamp_autovacuum(&mut self, unix_us: i64) {
        self.last_autovacuum_us = Some(unix_us);
    }

    pub fn stamp_analyze(&mut self, unix_us: i64) {
        self.last_analyze_us = Some(unix_us);
    }

    /// Rows no committed deletion has removed.
    #[must_use]
    pub fn live_row_count(&self) -> u64 {
        (self.rows.len() as u64).saturating_sub(self.dead_rows)
    }

    #[must_use]
    pub fn heap_pages(&self) -> i32 {
        RelSize::pages_for(self.hot_bytes)
    }

    /// An index always has a page, even empty.
    #[must_use]
    pub fn index_pages(idx: &Index) -> i32 {
        RelSize::pages_for(idx.kind.approx_resident_bytes()).max(1)
    }

    /// Entries of `idx` that point at a live row.
    #[must_use]
    pub fn live_index_entries(&self, idx: &Index) -> u64 {
        let live = |loc: RowLocator| match loc {
            RowLocator::Hot(slot) => self
                .headers
                .get(slot)
                .is_some_and(|h| h.xmax == crate::row_header::XMAX_ALIVE),
            RowLocator::Cold { .. } => true,
        };
        let count = |p: &crate::posting::PostingList| p.iter_copied().filter(|l| live(*l)).count();
        let n: usize = match &idx.kind {
            IndexKind::BTree(map) => map.iter().map(|(_, p)| count(p)).sum(),
            IndexKind::BTreeMulti(map) => map.iter().map(|(_, p)| count(p)).sum(),
            IndexKind::Gin(map)
            | IndexKind::GinTrgm(map)
            | IndexKind::GinFulltext(map)
            | IndexKind::GinJsonb(map) => map.iter().map(|(_, p)| count(p)).sum(),
            IndexKind::Brin { .. } | IndexKind::Nsw(_) => return self.live_row_count(),
        };
        n as u64
    }

    /// What building `idx` counts, for an index over every row: one per
    /// posting for an inverted index, one per block range for BRIN, one
    /// per row otherwise.
    #[must_use]
    pub fn built_index_size(&self, idx: &Index) -> RelSize {
        let tuples = match &idx.kind {
            IndexKind::Gin(_)
            | IndexKind::GinTrgm(_)
            | IndexKind::GinFulltext(_)
            | IndexKind::GinJsonb(_) => self.live_index_entries(idx),
            IndexKind::Brin { .. } => (self.heap_pages() as u64).div_ceil(BRIN_RANGE_PAGES).max(1),
            _ => self.live_row_count(),
        };
        RelSize {
            pages: Self::index_pages(idx),
            tuples: tuples as f32,
        }
    }

    #[must_use]
    pub fn measured_heap_size(&self) -> RelSize {
        RelSize {
            pages: self.heap_pages(),
            tuples: self.live_row_count() as f32,
        }
    }
}

/// Heap pages one BRIN summary covers (PostgreSQL's default
/// `pages_per_range`).
const BRIN_RANGE_PAGES: u64 = 128;

impl Catalog {
    pub(crate) fn write_estimates(&self, out: &mut Vec<u8>) {
        write_u32(out, u32::try_from(self.tables.len()).expect("≤ 4G tables"));
        for t in &self.tables {
            let e = &t.estimates;
            write_str(out, &t.schema.name);
            write_rel_size(out, e.heap);
            write_u32(out, u32::try_from(e.indexes.len()).expect("≤ 4G indexes"));
            for (name, size) in &e.indexes {
                write_str(out, name);
                write_rel_size(out, *size);
            }
        }
    }

    pub(crate) fn read_estimates(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        let n = cur.read_u32()?;
        for _ in 0..n {
            let key = cur.read_str()?;
            let heap = read_rel_size(cur)?;
            let mut indexes = BTreeMap::new();
            for _ in 0..cur.read_u32()? {
                let name = cur.read_str()?;
                indexes.insert(name, read_rel_size(cur)?);
            }
            let Some(&pos) = self.by_name.get(key.as_str()) else {
                return Err(StorageError::Corrupt(format!(
                    "size estimate for unknown table {key:?}"
                )));
            };
            Arc::make_mut(&mut self.tables[pos]).estimates = RelEstimates { heap, indexes };
        }
        Ok(())
    }

    /// An image from before estimates were kept: take its tables as they
    /// stand, which is what its binary reported. The engine measures the
    /// indexes, which it alone can tell apart.
    pub(crate) fn measure_legacy_estimates(&mut self) {
        for t in self.tables.iter_mut().map(Arc::make_mut) {
            t.estimates.heap = t.measured_heap_size();
        }
    }
}

fn write_rel_size(out: &mut Vec<u8>, s: RelSize) {
    out.extend_from_slice(&s.pages.to_le_bytes());
    out.extend_from_slice(&s.tuples.to_le_bytes());
}

fn read_rel_size(cur: &mut Cursor) -> Result<RelSize, StorageError> {
    Ok(RelSize {
        pages: cur.read_i32()?,
        tuples: cur.read_f32()?,
    })
}

impl IndexKind {
    /// v7.31 (memory campaign, C2) — bytes this index variant holds
    /// resident in RAM, computed by walking its OWN structure rather
    /// than a parametric guess made by the engine. Replaces the old
    /// `spg_admin::memory_stats` inline match, which charged NSW with
    /// a stale `m_max_0 * 8` per node (neighbour slots are `u32` = 4 B
    /// since v6.1.x, and most nodes never fill `m_max_0`) and lumped
    /// every GIN family index into a flat 1 KiB token — a gross
    /// undercount for the text-heavy posting lists that dominate
    /// mailrs' footprint. Per-entry container overhead uses the
    /// 3-word (24 B on 64-bit) `Vec`/`String` header as the charge.
    ///
    /// O(index entries): operator/monitoring surface (`memory_stats` /
    /// `spg_memory_stats`), not a query path.
    #[must_use]
    pub fn approx_resident_bytes(&self) -> u64 {
        const HEADER: usize = 24; // Vec/String 3-word header on 64-bit.
        let loc = core::mem::size_of::<RowLocator>();
        match self {
            IndexKind::BTree(map) => {
                let key = core::mem::size_of::<IndexKey>();
                map.iter()
                    .map(|(_, locs)| (key + HEADER + locs.len() * loc) as u64)
                    .sum()
            }
            // v7.38.1 (L12) — multi keys own a boxed slice of components.
            IndexKind::BTreeMulti(map) => {
                let key = core::mem::size_of::<IndexKey>();
                map.iter()
                    .map(|(k, locs)| (HEADER + k.len() * key + HEADER + locs.len() * loc) as u64)
                    .sum()
            }
            IndexKind::Nsw(g) => {
                // `levels` is one byte per node; each layer's adjacency
                // is a `Vec<u32>` per node whose actual length we walk
                // (the dense layer-0 list dominates, but upper layers
                // are sparse — the old estimate ignored that).
                let mut b = g.levels.len() as u64;
                for layer in &g.layers {
                    for nbrs in layer.iter() {
                        b += (HEADER + nbrs.len() * core::mem::size_of::<u32>()) as u64;
                    }
                }
                b
            }
            // BRIN carries NO in-memory key→locator map (the (min,max)
            // summaries live in cold-segment sidecars on disk); the
            // resident footprint is just the column-type token.
            IndexKind::Brin { .. } => core::mem::size_of::<DataType>() as u64,
            IndexKind::Gin(map)
            | IndexKind::GinTrgm(map)
            | IndexKind::GinFulltext(map)
            | IndexKind::GinJsonb(map) => map
                .iter()
                .map(|(word, postings)| {
                    (word.len() + HEADER + HEADER + postings.len() * loc) as u64
                })
                .sum(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog_with_rows(n: i64) -> Catalog {
        let mut c = Catalog::new();
        c.create_table(TableSchema::new(
            "t",
            alloc::vec![ColumnSchema::new("a", DataType::BigInt, false)],
        ))
        .unwrap();
        let t = c.get_mut("t").unwrap();
        for i in 0..n {
            t.insert(Row::new(alloc::vec![Value::BigInt(i)])).unwrap();
        }
        c
    }

    #[test]
    fn an_estimate_is_written_and_read_back() {
        let mut c = catalog_with_rows(3);
        c.get_mut("t").unwrap().estimates_mut().indexes.insert(
            "t_a".into(),
            RelSize {
                pages: 1,
                tuples: 2.0,
            },
        );
        let c2 = Catalog::deserialize(&c.serialize()).unwrap();
        let e = c2.get("t").unwrap().estimates();
        assert_eq!(e.heap, RelSize::UNMEASURED);
        assert_eq!(e.indexes["t_a"].tuples, 2.0);
    }

    #[test]
    fn an_older_image_reports_its_tables_as_they_stand() {
        let c = catalog_with_rows(3);
        let c2 = Catalog::deserialize(&c.serialize_at(108)).unwrap();
        assert_eq!(c2.get("t").unwrap().estimates().heap.tuples, 3.0);
    }
}
