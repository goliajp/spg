//! 9.2.0 — a database an older release left with only its log keeps the
//! OIDs that release gave its objects.
//!
//! An embedded database writes a snapshot when it is dropped, so one that
//! has only its WAL is one whose process died. Opened by 9.2.0 it was read
//! as a new database and every object was numbered again (a table 16384
//! came back as 1000000); the numbers are now the ones 9.1.0 reported
//! (`xtests/upgrade-fixtures/embedded/910-wal`, written by
//! spg-embedded 9.1.0 and then abandoned without its Drop).

#[path = "common/mod.rs"]
mod common;

use spg_embedded::Database;
use spg_storage::Value;
use std::path::Path;

const OIDS: &str = "SELECT 't'::regclass::oid::text || ',' || 'mood'::regtype::oid::text \
                    || ',' || (SELECT oid FROM pg_proc WHERE proname = 'f')::text";

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-upgrade-oids-{tag}-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn oids(db: &mut Database) -> String {
    match db.query(OIDS).unwrap()[0][0].clone() {
        Value::Text(s) => s.to_string(),
        other => panic!("{other:?}"),
    }
}

/// A copy of the log 9.1.0 left, as the database file to open.
fn log_910_left(tag: &str) -> std::path::PathBuf {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/embedded/910-wal/d.spgdb.wal");
    let dir = scratch(tag);
    let wal = dir.join("d.spgdb.wal");
    std::fs::create_dir_all(&wal).unwrap();
    for entry in std::fs::read_dir(&fixture).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), wal.join(entry.file_name())).unwrap();
    }
    dir.join("d.spgdb")
}

#[test]
fn a_log_910_left_keeps_its_numbers() {
    let mut db = Database::open_path(log_910_left("910")).unwrap();
    assert_eq!(oids(&mut db), "16384,50001,400001");
}

/// 9.1.0 kept no array types; its enum gets one when opened, and keeps it.
#[test]
fn a_type_910_made_gets_an_array_type_that_stays() {
    const ARRAY: &str = "SELECT '_mood'::regtype::oid::text || ',' || \
                         ((SELECT typarray FROM pg_type WHERE typname = 'mood') = '_mood'::regtype::oid)::text";
    let path = log_910_left("910-array");
    let first = {
        let mut db = Database::open_path(&path).unwrap();
        let first = db.query(ARRAY).unwrap()[0][0].clone();
        assert_eq!(oids(&mut db), "16384,50001,400001");
        first
    };
    let Value::Text(seen) = &first else {
        panic!("{first:?}")
    };
    assert!(seen.ends_with(",true") && !seen.starts_with("0,"), "{seen}");
    let mut db = Database::open_path(&path).unwrap();
    assert_eq!(db.query(ARRAY).unwrap()[0][0], first);
}

/// 9.1.0 gave a table's row type the table's own oid; opened now, the
/// table gets a row type of its own, and keeps it.
#[test]
fn a_table_910_made_gets_a_row_type_that_stays() {
    const ROW: &str = "SELECT reltype::text || ',' || (reltype <> oid)::text || ',' || \
                       format_type(reltype, NULL) FROM pg_class WHERE relname = 't'";
    let path = log_910_left("910-row");
    let first = {
        let mut db = Database::open_path(&path).unwrap();
        let first = db.query(ROW).unwrap()[0][0].clone();
        assert_eq!(oids(&mut db), "16384,50001,400001");
        first
    };
    let Value::Text(seen) = &first else {
        panic!("{first:?}")
    };
    assert!(
        seen.ends_with(",true,t") && !seen.starts_with("0,"),
        "{seen}"
    );
    let mut db = Database::open_path(&path).unwrap();
    assert_eq!(db.query(ROW).unwrap()[0][0], first);
}

#[test]
fn a_new_database_keeps_its_numbers_through_a_crash() {
    let dir = scratch("new");
    let before = {
        let mut db = Database::open_path(dir.join("d.spgdb")).unwrap();
        for sql in [
            "CREATE TABLE t (a int)",
            "CREATE TYPE mood AS ENUM ('a')",
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        ] {
            db.execute(sql).unwrap();
        }
        let before = oids(&mut db);
        // a crash: no snapshot on the way out
        std::mem::forget(db);
        before
    };
    Database::force_unlock(dir.join("d.spgdb")).unwrap();
    let mut db = Database::open_path(dir.join("d.spgdb")).unwrap();
    assert_eq!(oids(&mut db), before);
}
