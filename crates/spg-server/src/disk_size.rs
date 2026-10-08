//! The bytes the database occupies on disk, which `pg_database_size`
//! reports: its data file and its write-ahead log.

use std::path::PathBuf;
use std::sync::OnceLock;

static FILES: OnceLock<Vec<PathBuf>> = OnceLock::new();

pub(crate) fn watch(files: Vec<PathBuf>) {
    let _ = FILES.set(files);
}

pub(crate) fn bytes() -> u64 {
    FILES.get().map_or(0, |files| {
        files
            .iter()
            .filter_map(|p| std::fs::metadata(p).ok())
            .map(|m| m.len())
            .sum()
    })
}
