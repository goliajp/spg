//! A crash after a checkpoint renamed its snapshot into place and before
//! it logged its marker (the `checkpoint_cow_swap_post` point): the
//! snapshot already holds the rows the log records above the previous
//! marker. Recovery must start above what the snapshot holds, or it
//! inserts a key twice and refuses to open over a delete whose row is
//! already gone.
//!
//! The checkpoint runs on its own thread, out of reach of a test's
//! injection scope, so the test lays down that state itself: a full
//! checkpoint, then the log as it stood before the marker was written.

use spg_embedded::{Database, Value};
use std::path::{Path, PathBuf};

struct Scratch(PathBuf);
impl Scratch {
    fn new(label: &str) -> Self {
        let p = std::env::temp_dir().join("spg-tests").join(format!(
            "spg-embedded-ckpt-window-{label}-{}-{}",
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

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
}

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

fn expect(pairs: &[(i64, &str)]) -> Vec<(i64, String)> {
    pairs.iter().map(|(k, v)| (*k, (*v).to_string())).collect()
}

#[test]
fn recovery_after_a_crash_between_snapshot_rename_and_marker_keeps_rows_exact() {
    let s = Scratch::new("post-rename");
    let db_path = s.0.join("app.db");
    let wal = wal_dir_of(&db_path);
    let saved = s.0.join("wal-before-marker");
    {
        let mut db = Database::open_path(&db_path).unwrap();
        db.set_checkpoint_threshold_bytes(u64::MAX);
        db.execute("CREATE TABLE t (k INT PRIMARY KEY, v TEXT NOT NULL)")
            .unwrap();
        for (k, v) in [(1, "a"), (2, "b"), (3, "c")] {
            db.execute(&format!("INSERT INTO t VALUES ({k}, '{v}')"))
                .unwrap();
        }
        db.execute("CHECKPOINT").unwrap();
        db.execute("INSERT INTO t VALUES (4, 'd')").unwrap();
        db.execute("UPDATE t SET v = 'B' WHERE k = 2").unwrap();
        db.execute("DELETE FROM t WHERE k = 3").unwrap();
        copy_dir(&wal, &saved);
        db.execute("CHECKPOINT").unwrap();
        db.simulate_crash();
    }
    // the snapshot is the second checkpoint's; the log never got its marker
    std::fs::remove_dir_all(&wal).unwrap();
    copy_dir(&saved, &wal);
    Database::force_unlock(&db_path).unwrap();

    let after = expect(&[(1, "a"), (2, "B"), (4, "d")]);
    let mut db = Database::open_path(&db_path).unwrap();
    assert_eq!(rows(&mut db), after);
    assert_eq!(
        format!(
            "{:?}",
            db.query("SELECT count(*), count(DISTINCT k) FROM t")
                .unwrap()
        ),
        format!("{:?}", vec![vec![Value::BigInt(3), Value::BigInt(3)]])
    );
    // what commits after the recovery is logged above what the snapshot holds
    db.execute("INSERT INTO t VALUES (5, 'e')").unwrap();
    db.simulate_crash();
    Database::force_unlock(&db_path).unwrap();
    let mut db = Database::open_path(&db_path).unwrap();
    assert_eq!(
        rows(&mut db),
        expect(&[(1, "a"), (2, "B"), (4, "d"), (5, "e")])
    );
}
