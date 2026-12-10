//! 9.2.0 — a log a release before 9.2.0 left, opened by this one: its
//! statements run as they ran there, and one this release cannot run at
//! all stops the open instead of being skipped.
//!
//! The fixture (`xtests/upgrade-fixtures/replay-resolution/embedded-910-wal`)
//! is what spg-embedded 9.1.0 left when its process ended without the
//! Drop, run with `SPG_WAL_ROW_REDO=0` so that it logged every write as
//! its statement (by default it logs a write's rows, which replay as they
//! are), after
//!
//! ```text
//!   CREATE FUNCTION num_nulls(a int, b int) RETURNS int LANGUAGE sql AS 'SELECT 42'
//!   CREATE TABLE t (id int, v int)
//!   INSERT INTO t VALUES (1, num_nulls(1,'abc'))    9.1.0 ran the built-in: 0
//!   INSERT INTO t VALUES (2, num_nulls(1,2))        9.1.0 ran the built-in: 0
//!   INSERT INTO t VALUES (3, 10)
//!   CREATE TABLE u (a int PRIMARY KEY, b text)
//!   INSERT INTO u VALUES (1, 'x'), (2, 'y')
//!   UPDATE u SET b = 'z' WHERE a = 2
//! ```
//!
//! PostgreSQL 18.6, and this release, call the user's `num_nulls` for both
//! calls: the first fails to read 'abc' as an integer, the second gives 42.

use spg_embedded::Database;
use spg_storage::Value;
use std::path::{Path, PathBuf};

const T: &str = "SELECT string_agg(id || ':' || v, ',' ORDER BY id) FROM t";
const U: &str = "SELECT string_agg(a || b, ',' ORDER BY a) FROM u";

fn text(db: &mut Database, sql: &str) -> String {
    match db.query(sql).unwrap()[0][0].clone() {
        Value::Text(s) => s.to_string(),
        other => panic!("{sql}: {other:?}"),
    }
}

/// A copy of the log 9.1.0 left; the database file to open, and its WAL directory.
fn log_910_left(tag: &str) -> (PathBuf, PathBuf) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/embedded-910-wal/d.spgdb.wal");
    let dir = std::env::temp_dir().join("spg-tests").join(format!(
        "spg-replay-older-{tag}-{}",
        crate::common::unique_nanos()
    ));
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

#[test]
fn a_log_910_left_replays_to_what_it_committed() {
    let (path, wal) = log_910_left("rows");
    {
        let mut db = Database::open_path(&path).unwrap();
        // what 9.1.0 answered before its process ended
        assert_eq!(text(&mut db, T), "1:0,2:0,3:10");
        assert_eq!(text(&mut db, U), "1x,2z");
        assert_eq!(quarantine_files(&wal), 0);
        // what this release writes runs by its own rule, after a crash too
        db.execute("INSERT INTO t VALUES (4, num_nulls(1, 2))")
            .unwrap();
        assert!(
            db.execute("INSERT INTO t VALUES (5, num_nulls(1, 'abc'))")
                .is_err()
        );
        db.execute("UPDATE u SET b = 'w' WHERE a = 1").unwrap();
        db.execute("CREATE TABLE w AS SELECT num_nulls(1, 2) AS n")
            .unwrap();
        db.simulate_crash();
    }
    Database::force_unlock(&path).unwrap();
    let mut db = Database::open_path(&path).unwrap();
    assert_eq!(text(&mut db, T), "1:0,2:0,3:10,4:42");
    assert_eq!(text(&mut db, U), "1w,2z");
    assert_eq!(text(&mut db, "SELECT n::text FROM w"), "42");
    assert_eq!(quarantine_files(&wal), 0);
}

/// A v3 auto-commit SQL record, as releases before 7.18 wrote them.
fn sql_record(sql: &str) -> Vec<u8> {
    let mut body = vec![0x01];
    body.extend_from_slice(sql.as_bytes());
    let mut rec = (u32::try_from(sql.len()).unwrap() | 0xC000_0000)
        .to_le_bytes()
        .to_vec();
    rec.extend_from_slice(&spg_crypto::crc32::crc32(&body).to_le_bytes());
    rec.extend_from_slice(&body);
    rec
}

/// 9.2.0 takes what depends on a materialized view with it, and refuses
/// the drop without CASCADE. A release before 9.2.0 dropped the view
/// alone and logged the statement as written: replayed, it takes the
/// view alone again, and the view reading it stays.
///
/// The statements go in as v3 records, which carry no LSN, after the v6
/// records 9.1.0 wrote. That is not a log 9.1.0 itself would write, but
/// it decides the same: a record replays as an older release's when no
/// VERSION record came before it in its chunk, whatever its frame, and
/// 9.1.0 wrote none.
#[test]
fn a_910_matview_drop_replays_taking_the_view_alone() {
    let (path, wal) = log_910_left("matview-drop");
    let chunk = std::fs::read_dir(&wal)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "wal"))
        .unwrap();
    let mut bytes = std::fs::read(&chunk).unwrap();
    for sql in [
        "CREATE MATERIALIZED VIEW mv AS SELECT id FROM t",
        "CREATE VIEW dv AS SELECT id FROM mv",
        "DROP MATERIALIZED VIEW mv",
    ] {
        bytes.extend_from_slice(&sql_record(sql));
    }
    std::fs::write(&chunk, &bytes).unwrap();
    let mut db = Database::open_path(&path).unwrap();
    assert_eq!(
        text(
            &mut db,
            "SELECT string_agg(relname, ',' ORDER BY relname) FROM pg_class \
             WHERE relname IN ('t', 'mv', 'dv')"
        ),
        "dv,t"
    );
    assert_eq!(text(&mut db, T), "1:0,2:0,3:10");
    assert_eq!(quarantine_files(&wal), 0);
}

/// A statement in an older release's log that fails here even as that
/// release ran it (made up: no release logs a statement that failed)
/// stops the open, names itself, and leaves the files as they were, for
/// the release that wrote them to open.
#[test]
fn a_910_statement_that_fails_here_stops_the_open() {
    let (path, wal) = log_910_left("refused");
    let chunk = std::fs::read_dir(&wal)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "wal"))
        .unwrap();
    let mut bytes = std::fs::read(&chunk).unwrap();
    let at = bytes.len();
    bytes.extend_from_slice(&sql_record("INSERT INTO no_such_table VALUES (1)"));
    std::fs::write(&chunk, &bytes).unwrap();
    let Err(e) = Database::open_path(&path) else {
        panic!("opened a log it cannot replay");
    };
    let e = format!("{e}");
    assert!(
        e.contains(&format!("WAL replay stopped at offset {at}"))
            && e.contains("INSERT INTO no_such_table VALUES (1)")
            && e.contains("before 9.2.0"),
        "{e}"
    );
    assert_eq!(std::fs::read(&chunk).unwrap(), bytes);
    assert!(!path.exists());
    assert_eq!(quarantine_files(&wal), 0);
}
