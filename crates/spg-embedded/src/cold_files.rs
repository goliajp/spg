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
    /// `opts` allows have gathered. `settled` is how many the last pass had
    /// to leave as they were; they do not count, or every tick would merge
    /// the rest again.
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
        let mut merged = 0;
        for (table, index, report) in &reports {
            merged += usize::from(report.merged_segment_id.is_some());
            if let Some(e) = &report.failed {
                eprintln!("spg-embedded: background compact on {table}.{index} failed: {e:?}");
            }
        }
        *settled = self.cold_segment_count().saturating_sub(merged);
    }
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
}
