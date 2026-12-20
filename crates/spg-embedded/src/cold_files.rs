//! The cold-segment files beside the database: one per segment, listed in
//! the manifest the next checkpoint writes.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::PoisonError;

use spg_engine::EngineError;

use crate::{Database, FreezerOptions, fadvise_dontneed_file, fsync_dir, io_err};

/// Writes `bytes` as `dir`'s file for `segment_id` and answers its path.
/// The file and its directory entry are on disk when this returns: the next
/// snapshot refers to the segment.
fn write_segment_file(dir: &Path, segment_id: u32, bytes: &[u8]) -> Result<PathBuf, EngineError> {
    std::fs::create_dir_all(dir).map_err(io_err)?;
    let path = dir.join(format!("seg_{segment_id}.spg"));
    let tmp = dir.join(format!("seg_{segment_id}.spg.tmp"));
    let mut f = std::fs::File::create(&tmp).map_err(io_err)?;
    f.write_all(bytes).map_err(io_err)?;
    f.sync_all().map_err(io_err)?;
    std::fs::rename(&tmp, &path).map_err(io_err)?;
    fsync_dir(dir);
    // a long-running freezer would otherwise fill the page cache with
    // segments nobody reads
    fadvise_dontneed_file(&path);
    Ok(path)
}

impl Database {
    /// v7.1.4 — freeze the oldest `max_rows` of `table_name`'s
    /// hot tier into a brand-new cold-tier segment + persist
    /// it to disk. Same semantics as `spg-server`'s freezer
    /// thread; embedded just runs the freeze synchronously on
    /// the caller's thread. The manifest lists it from the next
    /// `checkpoint()` (or Drop) on.
    pub fn freeze_oldest_to_cold(
        &mut self,
        table_name: &str,
        index_name: &str,
        max_rows: usize,
    ) -> Result<spg_storage::FreezeReport, EngineError> {
        let report = self
            .engine
            .freeze_oldest_to_cold(table_name, index_name, max_rows)?;
        self.save_segments()?;
        Ok(report)
    }

    /// Gives every segment of the catalog its file and forgets the files of
    /// those a compaction retired. Every checkpoint does this first: a
    /// snapshot naming a segment that is in memory only loses its rows.
    pub(crate) fn save_segments(&self) -> Result<(), EngineError> {
        let Some(p) = &self.persistence else {
            return Ok(());
        };
        let catalog = self.engine.catalog();
        let mut paths = (p.cold_segment_paths.lock()).unwrap_or_else(PoisonError::into_inner);
        for id in catalog.cold_segment_ids_global() {
            if let Some(segment) = catalog.cold_segment(id)
                && !paths.contains_key(&id)
            {
                let path = write_segment_file(&p.cold_segments_dir, id, segment.bytes())?;
                paths.insert(id, path);
            }
        }
        paths.retain(|id, _| catalog.cold_segment(*id).is_some());
        Ok(())
    }

    /// The background freezer's compaction: one pass when more segments than
    /// `opts` allows have gathered. `settled` is how many there were
    /// after the last pass. They do not count: where a pass leaves more than
    /// `opts` allows, every tick would merge the one it has just frozen.
    pub(crate) fn compact_when_due(&mut self, opts: &FreezerOptions, settled: &mut usize) {
        let segments = self.cold_segment_count();
        *settled = segments.min(*settled);
        if segments - *settled <= opts.compact_when_segments_exceed {
            return;
        }
        let reports = match self
            .engine
            .compact_cold_segments_with_target(opts.compact_target_bytes)
        {
            Ok(reports) => reports,
            Err(e) => {
                eprintln!("spg-embedded: background compact failed (segments={segments}): {e:?}");
                return;
            }
        };
        if let Err(e) = self.save_segments() {
            eprintln!("spg-embedded: merged segments were not written: {e:?}");
        }
        for (table, index, report) in &reports {
            if let Some(e) = &report.failed {
                eprintln!("spg-embedded: background compact on {table}.{index} failed: {e:?}");
            }
        }
        *settled = self.cold_segment_count();
    }
}

/// v7.2.1 — pick the highest-`hot_bytes` user table with a
/// BTree integer-PK index. Returns `(table, index_name)` so the
/// caller can dispatch through `freeze_oldest_to_cold`.
pub(crate) fn pick_freeze_target(db: &Database) -> Option<(String, String)> {
    let cat = db.engine.catalog();
    let mut best: Option<(String, String, u64)> = None;
    for name in cat.table_names() {
        let Some(t) = cat.get(&name) else { continue };
        if t.row_count() == 0 {
            continue;
        }
        let cols = &t.schema().columns;
        let Some(idx) = t.indices().iter().find(|i| {
            matches!(i.kind, spg_storage::IndexKind::BTree(_))
                && i.column_position < cols.len()
                && matches!(
                    cols[i.column_position].ty,
                    spg_storage::DataType::SmallInt
                        | spg_storage::DataType::Int
                        | spg_storage::DataType::BigInt
                )
        }) else {
            continue;
        };
        let hot = t.hot_bytes();
        match best {
            None => best = Some((name, idx.name.clone(), hot)),
            Some((_, _, best_hot)) if hot > best_hot => {
                best = Some((name, idx.name.clone(), hot));
            }
            _ => {}
        }
    }
    best.map(|(t, i, _)| (t, i))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pass counts the segments gathered since the last one, also when a
    /// `COMPACT COLD SEGMENTS` between them left fewer than that one did.
    #[test]
    fn segments_gathered_after_a_statement_merged_some_are_due() {
        let mut db = Database::open_in_memory();
        db.execute("CREATE TABLE t (id int PRIMARY KEY)").unwrap();
        db.execute("INSERT INTO t VALUES (1), (2), (3), (4)")
            .unwrap();
        let opts = FreezerOptions {
            compact_when_segments_exceed: 1,
            ..FreezerOptions::default()
        };
        let mut settled = 10;
        for left in [1, 2, 1] {
            db.freeze_oldest_to_cold("t", "t_pkey", 1).unwrap();
            db.compact_when_due(&opts, &mut settled);
            assert_eq!(db.cold_segment_count(), left);
        }
    }

    /// More segments than the threshold are left for good here; a tick that
    /// counted them would merge the one it has just frozen every time.
    #[test]
    fn a_pass_waits_for_as_many_new_segments_as_the_threshold_allows() {
        let mut db = Database::open_in_memory();
        for sql in [
            "CREATE TABLE t (id int PRIMARY KEY)",
            "INSERT INTO t SELECT generate_series(1, 9)",
            "CREATE TABLE a (id int PRIMARY KEY)",
            "INSERT INTO a VALUES (1)",
            "CREATE TABLE b (id int PRIMARY KEY)",
            "INSERT INTO b VALUES (1)",
        ] {
            db.execute(sql).unwrap();
        }
        for table in ["a", "b"] {
            let pkey = format!("{table}_pkey");
            db.freeze_oldest_to_cold(table, &pkey, 1).unwrap();
        }
        let opts = FreezerOptions {
            compact_when_segments_exceed: 1,
            ..FreezerOptions::default()
        };
        let mut settled = 0;
        db.freeze_oldest_to_cold("t", "t_pkey", 1).unwrap();
        db.compact_when_due(&opts, &mut settled);
        assert_eq!((db.cold_segment_count(), settled), (3, 3), "the first pass");
        for left in [4, 3, 4, 3, 4, 3] {
            db.freeze_oldest_to_cold("t", "t_pkey", 1).unwrap();
            db.compact_when_due(&opts, &mut settled);
            assert_eq!(db.cold_segment_count(), left);
        }
    }
}
