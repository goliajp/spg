//! An autocommit write is logged as its rows, each named by the table's
//! key, so replay finds the row it changes by its key wherever the
//! snapshot holds it. A row the log names that the snapshot does not hold
//! stops recovery: the log and the data have parted.
//!
//! Each case logs `DELETE FROM t WHERE k = 20` above a checkpoint, then
//! puts beneath that log a snapshot whose rows were laid down in another
//! order (so every row sits at another position and carries another row
//! id), or one that lacks the row.

use spg_embedded::{Database, Value};
use std::path::{Path, PathBuf};

struct Scratch(PathBuf);
impl Scratch {
    fn new(label: &str) -> Self {
        let p = std::env::temp_dir().join("spg-tests").join(format!(
            "spg-embedded-keyed-redo-{label}-{}-{}",
            crate::common::unique_nanos(),
            std::process::id()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn wal_dir_of(db_path: &Path) -> PathBuf {
    let mut name = db_path.file_name().unwrap().to_os_string();
    name.push(".wal");
    db_path.with_file_name(name)
}

const CREATE: &str = "CREATE TABLE t (k INT PRIMARY KEY, v TEXT NOT NULL)";

/// A database at `dir/log.db` whose snapshot holds k = 10, 20, 30 and
/// whose log, above it, deletes k = 20; left as a crash leaves it.
fn logged_delete(dir: &Path) -> PathBuf {
    let db_path = dir.join("log.db");
    let mut db = Database::open_path(&db_path).unwrap();
    db.set_checkpoint_threshold_bytes(u64::MAX);
    db.execute(CREATE).unwrap();
    db.execute("INSERT INTO t VALUES (10, 'a'), (20, 'b'), (30, 'c')")
        .unwrap();
    db.execute("CHECKPOINT").unwrap();
    db.execute("DELETE FROM t WHERE k = 20").unwrap();
    db.simulate_crash();
    Database::force_unlock(&db_path).unwrap();
    db_path
}

/// The snapshot of a database that ran `writes` after creating `t`.
fn snapshot_after(dir: &Path, writes: &[&str]) -> Vec<u8> {
    let db_path = dir.join("other.db");
    {
        let mut db = Database::open_path(&db_path).unwrap();
        db.execute(CREATE).unwrap();
        for w in writes {
            db.execute(w).unwrap();
        }
        db.execute("CHECKPOINT").unwrap();
    }
    std::fs::read(&db_path).unwrap()
}

/// Rows in another order: an earlier row, gone again, took the first id.
const SHIFTED: &[&str] = &[
    "INSERT INTO t VALUES (5, 'x')",
    "DELETE FROM t WHERE k = 5",
    "VACUUM t",
    "INSERT INTO t VALUES (30, 'c')",
    "INSERT INTO t VALUES (20, 'b')",
    "INSERT INTO t VALUES (10, 'a')",
];

/// The same rows without k = 20.
const WITHOUT_20: &[&str] = &["INSERT INTO t VALUES (30, 'c'), (10, 'a')"];

fn rows(db: &mut Database) -> Vec<(i64, String)> {
    db.query("SELECT k, v FROM t ORDER BY k")
        .unwrap()
        .into_iter()
        .map(|r| {
            let k = match &r[0] {
                Value::Int(n) => i64::from(*n),
                Value::BigInt(n) => *n,
                other => panic!("k: {other:?}"),
            };
            let v = match &r[1] {
                Value::Text(s) => s.to_string(),
                other => panic!("v: {other:?}"),
            };
            (k, v)
        })
        .collect()
}

fn expected() -> Vec<(i64, String)> {
    vec![(10, "a".into()), (30, "c".into())]
}

#[test]
fn recovery_deletes_the_logged_key_on_its_own_snapshot() {
    let s = Scratch::new("own");
    let db_path = logged_delete(&s.0);
    let mut db = Database::open_path(&db_path).unwrap();
    assert_eq!(rows(&mut db), expected());
}

#[test]
fn recovery_deletes_the_logged_key_where_the_snapshot_holds_it() {
    let s = Scratch::new("shifted");
    let db_path = logged_delete(&s.0);
    std::fs::write(&db_path, snapshot_after(&s.0, SHIFTED)).unwrap();
    let mut db = Database::open_path(&db_path).unwrap();
    assert_eq!(rows(&mut db), expected());
}

#[test]
fn recovery_refuses_a_logged_key_the_snapshot_lacks() {
    let s = Scratch::new("missing");
    let db_path = logged_delete(&s.0);
    std::fs::write(&db_path, snapshot_after(&s.0, WITHOUT_20)).unwrap();
    match Database::open_path(&db_path) {
        Ok(mut db) => panic!(
            "recovery opened over a log naming a missing row: {:?}",
            rows(&mut db)
        ),
        Err(e) => assert!(e.to_string().contains("no row"), "{e}"),
    }
}

#[test]
fn restore_from_wal_deletes_the_logged_key_where_the_snapshot_holds_it() {
    let s = Scratch::new("pitr-shifted");
    let db_path = logged_delete(&s.0);
    let snapshot = snapshot_after(&s.0, SHIFTED);
    let (mut db, report) =
        Database::restore_from_wal(&snapshot, &wal_dir_of(&db_path), &|_, _| true).unwrap();
    assert!(report.quarantined.is_empty(), "{:?}", report.quarantined);
    assert_eq!(rows(&mut db), expected());
}

#[test]
fn restore_from_wal_refuses_a_logged_key_the_snapshot_lacks() {
    let s = Scratch::new("pitr-missing");
    let db_path = logged_delete(&s.0);
    let snapshot = snapshot_after(&s.0, WITHOUT_20);
    match Database::restore_from_wal(&snapshot, &wal_dir_of(&db_path), &|_, _| true) {
        Ok((mut db, report)) => panic!(
            "restore replayed a log naming a missing row: {:?} {:?}",
            rows(&mut db),
            report.quarantined
        ),
        Err(e) => assert!(e.to_string().contains("no row"), "{e}"),
    }
}
