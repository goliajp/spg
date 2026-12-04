//! `spg wal-salvage --db <path>`: cut an embedded database's WAL at the
//! last intact record before damage that open refuses, keeping the cut
//! bytes in a file beside the WAL.

pub(crate) fn run(mut args: impl Iterator<Item = String>) {
    let mut db: Option<String> = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--db" => db = args.next(),
            other => return crate::die(&format!("unknown wal-salvage arg: {other}"), 2),
        }
    }
    let Some(db) = db else {
        return crate::die("usage: spg wal-salvage --db <path>", 2);
    };
    let s = match spg_embedded::salvage_wal(&db) {
        Ok(Some(s)) => s,
        Ok(None) => {
            println!("wal-salvage: {db}: the WAL has no damage; nothing cut");
            return;
        }
        Err(e) => return crate::die(&format!("wal-salvage failed: {e}"), 1),
    };
    println!(
        "wal-salvage: cut {} at byte {} ({} bytes after the damage)",
        s.chunk.display(),
        s.cut_at,
        s.cut_len
    );
    println!("wal-salvage: cut bytes saved to {}", s.saved_to.display());
    for (from, to) in &s.moved {
        println!(
            "wal-salvage: later chunk {} moved to {}",
            from.display(),
            to.display()
        );
    }
    if let Some(lsn) = s.snapshot_lsn {
        println!("wal-salvage: the snapshot holds the log up to LSN {lsn}; recorded beside it");
    }
    println!(
        "wal-salvage: {} commit(s) after the damage are no longer replayed; their bytes are in \
         the saved file(s)",
        s.lost_commits
    );
}
