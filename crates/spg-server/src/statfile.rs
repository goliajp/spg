//! The cumulative statistics over a clean shutdown, in a file beside the
//! log. It is read once and removed, so a server that crashed finds none
//! and starts them again, as PostgreSQL does.

use std::path::{Path, PathBuf};

use spg_engine::Engine;

fn path(wal_path: Option<&Path>, db_path: Option<&Path>) -> Option<PathBuf> {
    let mut name = wal_path.or(db_path)?.as_os_str().to_owned();
    name.push(".stats");
    Some(PathBuf::from(name))
}

/// After recovery, whose replay counted what it ran again.
pub(crate) fn load(engine: &Engine, wal_path: Option<&Path>, db_path: Option<&Path>) {
    engine.forget_cumulative_statistics();
    let Some(path) = path(wal_path, db_path) else {
        return;
    };
    let Ok(image) = std::fs::read(&path) else {
        return;
    };
    if let Err(e) = std::fs::remove_file(&path) {
        eprintln!(
            "spg-server: {} could not be removed ({e}); the statistics in it are not used",
            path.display()
        );
        return;
    }
    if !engine.load_cumulative_statistics(&image) {
        eprintln!(
            "spg-server: {} is in a form this version does not read; the statistics start again",
            path.display()
        );
    }
}

/// The server is stopping, its connections gone.
pub(crate) fn store(engine: &Engine, wal_path: Option<&Path>, db_path: Option<&Path>) {
    let Some(path) = path(wal_path, db_path) else {
        return;
    };
    let mut half = path.clone().into_os_string();
    half.push(".tmp");
    let half = PathBuf::from(half);
    let written = std::fs::write(&half, engine.cumulative_statistics())
        .and_then(|()| std::fs::rename(&half, &path));
    if let Err(e) = written {
        eprintln!(
            "spg-server: the statistics could not be written to {} ({e}); the next start has none",
            path.display()
        );
    }
}
