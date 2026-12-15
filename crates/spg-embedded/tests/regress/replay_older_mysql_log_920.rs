//! 9.2.0 — a log spg-embedded 9.1.0 left from a MySQL session replays as
//! 9.1.0 replayed it, and what this release writes after it names its own
//! session.
//!
//! The fixture (`xtests/upgrade-fixtures/replay-resolution/embedded-910-wal-mysql`)
//! is what spg-embedded 9.1.0 left when its process aborted, run with
//! `SPG_WAL_ROW_REDO=0`, after
//!
//! ```text
//!   CREATE TABLE p (a int PRIMARY KEY)
//!   CREATE TABLE k (a int, s varchar(3))
//!   BEGIN; SET sql_mode=''; INSERT INTO k VALUES (1,'toolong'); COMMIT
//!   INSERT INTO k VALUES (2,'toolong')
//! ```
//!
//! The same 9.1.0 program, opening a copy of what it left, read
//! `SELECT a, s FROM k ORDER BY a` as `(1, too), (2, too)`: its replay ran
//! the SET of the transaction's script, and the session that left in
//! MySQL's reading read the second INSERT so too.

use spg_embedded::{Database, Value, revert_wal_to_seq, sorted_wal_chunks};
use std::path::{Path, PathBuf};

const K: &str = "SELECT a, s FROM k ORDER BY a";

fn rows(db: &mut Database, sql: &str) -> String {
    let rows = db.query(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    rows.iter()
        .map(|r| {
            r.iter()
                .map(|v| match v {
                    Value::Null => "NULL".to_string(),
                    v => spg_engine::eval::value_to_text(v),
                })
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A copy of the log 9.1.0 left; the database file to open, and its WAL directory.
fn log_910_left(dir: &Path) -> (PathBuf, PathBuf) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/embedded-910-wal-mysql/d.spgdb.wal");
    let wal = dir.join("d.spgdb.wal");
    std::fs::create_dir_all(&wal).unwrap();
    for entry in std::fs::read_dir(&fixture).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), wal.join(entry.file_name())).unwrap();
    }
    (dir.join("d.spgdb"), wal)
}

fn quarantine_files(wal: &Path) -> usize {
    std::fs::read_dir(wal)
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with("quarantine-")
        })
        .count()
}

/// What a revert of the log `wal` (a directory or a file) to its end reads for `sql`.
fn reverted(wal: &Path, sql: &str) -> String {
    let out = wal.with_extension("reverted");
    revert_wal_to_seq(wal, u64::MAX, &out).unwrap();
    rows(
        &mut Database::restore(&std::fs::read(&out).unwrap()).unwrap(),
        sql,
    )
}

#[test]
fn a_mysql_log_910_left_replays_as_910_replayed_it() {
    let dir = tempfile::tempdir().unwrap();
    let (path, wal) = log_910_left(dir.path());
    assert_eq!(reverted(&wal, K), "1|too\n2|too");
    let mut db = Database::open_path(&path).unwrap();
    assert_eq!(rows(&mut db, K), "1|too\n2|too");
    assert_eq!(quarantine_files(&wal), 0);
}

/// The session 9.1.0's log left in MySQL's reading (kept on this first
/// open) is not the fresh one: what it writes names it, so it replays
/// the same after a crash.
#[test]
fn a_session_an_older_log_left_mysql_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let (path, wal) = log_910_left(dir.path());
    let mut db = Database::open_path(&path).unwrap();
    db.set_checkpoint_threshold_bytes(u64::MAX);
    db.execute("UPDATE k SET s = 'first-long' WHERE a = 1")
        .unwrap();
    db.execute("CHECKPOINT").unwrap();
    db.execute("UPDATE k SET s = 'second-long' WHERE a = 2")
        .unwrap();
    assert_eq!(rows(&mut db, K), "1|fir\n2|sec");
    db.simulate_crash();
    Database::force_unlock(&path).unwrap();
    let mut db = Database::open_path(&path).unwrap();
    assert_eq!(rows(&mut db, K), "1|fir\n2|sec");
    assert_eq!(quarantine_files(&wal), 0);
}

/// A chunk this release wrote in the fresh session, after the chunk 9.1.0
/// left in one file, replays in the fresh session; and the session the
/// first open kept is gone on the next.
#[test]
fn this_release_starts_from_the_default_after_an_older_chunk() {
    let dir = tempfile::tempdir().unwrap();
    let (_, wal) = log_910_left(dir.path());
    let older = sorted_wal_chunks(&wal).unwrap();
    let mut bytes = std::fs::read(&older[0]).unwrap();
    let fresh = wal.with_file_name("fresh.db");
    let mut db = Database::open_path(&fresh).unwrap();
    db.set_checkpoint_threshold_bytes(u64::MAX);
    // the first statement after the older chunk reads a backslash: the
    // session an older chunk left goes before it runs, not after
    db.execute(r"CREATE TABLE z AS SELECT 'a\\' AS s").unwrap();
    db.simulate_crash();
    let mut fresh_wal = fresh.into_os_string();
    fresh_wal.push(".wal");
    for chunk in sorted_wal_chunks(Path::new(&fresh_wal)).unwrap() {
        bytes.extend_from_slice(&std::fs::read(chunk).unwrap());
    }
    let both = wal.with_file_name("both.wal");
    std::fs::write(&both, &bytes).unwrap();
    assert_eq!(reverted(&both, "SELECT s FROM z"), r"a\\");

    let dir = tempfile::tempdir().unwrap();
    let (path, _) = log_910_left(dir.path());
    let mut db = Database::open_path(&path).unwrap();
    assert!(db.engine().session_image().speaks_mysql);
    db.simulate_crash();
    Database::force_unlock(&path).unwrap();
    let mut db = Database::open_path(&path).unwrap();
    let e = db
        .execute("UPDATE k SET s = 'toolong'")
        .expect_err("the fresh session is strict");
    assert!(e.to_string().contains("too long"), "{e}");
}
