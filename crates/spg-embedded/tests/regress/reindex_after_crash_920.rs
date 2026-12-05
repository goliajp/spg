//! 9.2.0 — what REINDEX builds survives a crash of the embedded database
//! before the next checkpoint: the statement reaches the log, and replay
//! builds the keys again.
//!
//! The fixture (`xtests/upgrade-fixtures/alter-collation-rekey/910-ckpt`)
//! is a checkpoint image the released 9.1.0 server wrote after
//!
//! ```text
//!   CREATE TABLE t1 (a text COLLATE "en_US"); CREATE INDEX i1 ON t1 (a COLLATE "C")
//!   CREATE TABLE t2 (a text COLLATE "en_US" PRIMARY KEY)
//!   CREATE TABLE t3 (a text COLLATE "en_US"); CREATE INDEX i3 ON t3 (a)
//!   rows 'a', 'B' in each, then ALTER TABLE tN ALTER a TYPE text COLLATE "C"
//! ```
//!
//! with every index still keyed under en_US, so an index probe for 'a'
//! finds nothing until REINDEX builds the keys from the rows. Reopening
//! the image alone does not repair them. PostgreSQL 18.6 answers 1 for
//! each probe after the same statements.

use spg_embedded::Database;
use spg_storage::Value;
use std::path::{Path, PathBuf};

const COUNTS: &str = "SELECT (SELECT count(*) FROM t1 WHERE a = 'a'), \
                      (SELECT count(*) FROM t2 WHERE a = 'a'), \
                      (SELECT count(*) FROM t3 WHERE a = 'a')";

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// A copy of the checkpoint image 9.1.0 left, as the database file to open.
fn image_910_left() -> PathBuf {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/alter-collation-rekey/910-ckpt");
    let dir = std::env::temp_dir().join("spg-tests").join(format!(
        "spg-reindex-crash-{}",
        crate::common::unique_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(fixture.join("d.spgdb"), dir.join("d.spgdb")).unwrap();
    copy_dir(&fixture.join("d.spg"), &dir.join("d.spg"));
    dir.join("d.spgdb")
}

fn counts(db: &mut Database) -> String {
    db.execute("SET enable_seqscan = off").unwrap();
    db.query(COUNTS).unwrap()[0]
        .iter()
        .map(|v| match v {
            Value::BigInt(n) => n.to_string(),
            other => panic!("{other:?}"),
        })
        .collect::<Vec<_>>()
        .join("|")
}

#[test]
fn reindex_keys_survive_a_crash_before_the_next_checkpoint() {
    let path = image_910_left();
    {
        let mut db = Database::open_path(&path).unwrap();
        assert_eq!(counts(&mut db), "0|0|0", "the image as 9.1.0 left it");
        db.simulate_crash();
    }
    Database::force_unlock(&path).unwrap();
    {
        let mut db = Database::open_path(&path).unwrap();
        assert_eq!(counts(&mut db), "0|0|0", "reopened, not repaired");
        db.execute("REINDEX INDEX i1").unwrap();
        db.execute("REINDEX TABLE t2").unwrap();
        db.execute("REINDEX INDEX i3").unwrap();
        assert_eq!(counts(&mut db), "1|1|1", "after REINDEX");
        db.simulate_crash();
    }
    Database::force_unlock(&path).unwrap();
    let mut db = Database::open_path(&path).unwrap();
    assert_eq!(counts(&mut db), "1|1|1", "replayed after the crash");
    let e = db.execute("INSERT INTO t2 VALUES ('a')").unwrap_err();
    assert!(
        format!("{e:?}").contains("duplicate key value violates unique constraint"),
        "{e:?}"
    );
}
