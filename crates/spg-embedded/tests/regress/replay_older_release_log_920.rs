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

pub(crate) fn text(db: &mut Database, sql: &str) -> String {
    match db.query(sql).unwrap()[0][0].clone() {
        Value::Text(s) => s.to_string(),
        other => panic!("{sql}: {other:?}"),
    }
}

/// A copy of the log 9.1.0 left; the database file to open, and its WAL directory.
pub(crate) fn log_910_left(tag: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join("spg-tests").join(format!(
        "spg-replay-older-{tag}-{}",
        crate::common::unique_nanos()
    ));
    copy_910_log("embedded-910-wal", &dir)
}

fn copy_910_log(fixture: &str, dir: &Path) -> (PathBuf, PathBuf) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution")
        .join(fixture)
        .join("d.spgdb.wal");
    let wal = dir.join("d.spgdb.wal");
    std::fs::create_dir_all(&wal).unwrap();
    for entry in std::fs::read_dir(&fixture).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), wal.join(entry.file_name())).unwrap();
    }
    (dir.join("d.spgdb"), wal)
}

pub(crate) fn quarantine_files(wal: &Path) -> usize {
    std::fs::read_dir(wal)
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with("quarantine-")
        })
        .count()
}

/// Check the result of an embedded 9.1.0 WAL after recovery and after reopening its checkpoint.
pub(crate) fn with_910_replay(fixture: &str, check: impl Fn(&mut Database)) {
    let dir = tempfile::tempdir().unwrap();
    let (path, wal) = copy_910_log(fixture, dir.path());
    {
        let mut db = Database::open_path(&path).unwrap();
        check(&mut db);
        assert_eq!(quarantine_files(&wal), 0);
        db.checkpoint().unwrap();
    }
    let mut db = Database::open_path(&path).unwrap();
    check(&mut db);
    assert_eq!(quarantine_files(&wal), 0);
}

/// `embedded-910-wal-generated-do` was recorded by `v9.1.0` with `SPG_WAL_ROW_REDO=0`.
/// The old release returned the same rows live and when opening a fresh copy of its log.
///
/// ```sql
/// CREATE TABLE t (id int PRIMARY KEY, n int, g int GENERATED ALWAYS AS (n * 2) STORED);
/// CREATE INDEX t_g_idx ON t (g);
/// INSERT INTO t (id, n) VALUES (1, 10), (2, 15);
/// DO $$ BEGIN
///   UPDATE t SET n = n + 1 WHERE id = 1;
///   INSERT INTO t (id, n) VALUES (3, 18);
/// END $$;
/// UPDATE t SET n = n + 2 WHERE g = 30;
/// ```
#[test]
fn replay_910_wal_preserves_committed_results() {
    with_910_replay("embedded-910-wal-generated-do", |db| {
        let rows = db.query("SELECT id, n, g FROM t ORDER BY id").unwrap();
        assert_eq!(
            rows,
            [
                vec![Value::Int(1), Value::Int(11), Value::Int(22)],
                vec![Value::Int(2), Value::Int(17), Value::Int(34)],
                vec![Value::Int(3), Value::Int(18), Value::Int(36)],
            ]
        );
        let lookup = "SELECT id FROM t WHERE g = 34";
        let plan = db.explain(lookup).unwrap().join("\n");
        assert!(plan.contains("t_g_idx"), "{plan}");
        assert_eq!(db.query(lookup).unwrap(), [vec![Value::Int(2)]]);
    });
}

/// `embedded-910-wal-mysql-update-null` was recorded by `v9.1.0` with `SPG_WAL_ROW_REDO=0`,
/// which refused each UPDATE to NULL and answered what `ordinary` reads, live and from a copy
/// of its log.
///
/// ```sql
/// CREATE TABLE t (id int PRIMARY KEY, n int NOT NULL DEFAULT 8, s varchar(12) NOT NULL,
///   d date NOT NULL, dt timestamp(3) NOT NULL);
/// CREATE INDEX t_d_idx ON t (d);
/// INSERT INTO t VALUES (1, 17, 'original', '2020-01-02', '2020-01-02 03:04:05.123'),
///   (2, 18, 'other', '2020-01-02', '2020-01-02 03:04:05.456');
/// SET sql_mode='';
/// UPDATE t SET n = NULL WHERE id = 1;
/// UPDATE t SET s = NULL WHERE id = 1;
/// UPDATE t SET d = NULL WHERE id = 1;
/// UPDATE t SET d = '2021-02-02', dt = '2021-02-02 05:06:07.890' WHERE id = 1;
/// ```
#[test]
fn replay_910_mysql_update_null_preserves_committed_results() {
    let ordinary = |db: &mut Database| {
        assert_eq!(
            db.query("SELECT id, n, s, d, dt FROM t ORDER BY id")
                .unwrap(),
            [
                vec![
                    Value::Int(1),
                    Value::Int(17),
                    Value::text("original"),
                    Value::Date(18_660),
                    Value::Timestamp(1_612_242_367_890_000),
                ],
                vec![
                    Value::Int(2),
                    Value::Int(18),
                    Value::text("other"),
                    Value::Date(18_263),
                    Value::Timestamp(1_577_934_245_456_000),
                ],
            ]
        );
        for (day, id) in [("2021-02-02", 1), ("2020-01-02", 2)] {
            let lookup = format!("SELECT id FROM t WHERE d = '{day}'");
            assert_eq!(db.query(&lookup).unwrap(), [vec![Value::Int(id)]]);
        }
    };
    with_910_replay("embedded-910-wal-mysql-update-null", ordinary);

    let dir = tempfile::tempdir().unwrap();
    let (path, wal) = copy_910_log("embedded-910-wal-mysql-update-null", dir.path());
    let mut db = Database::open_path(&path).unwrap();
    ordinary(&mut db);
    db.execute("SET sql_mode=''").unwrap();
    db.execute("UPDATE t SET n = NULL, s = NULL, d = NULL, dt = NULL WHERE id = 1")
        .unwrap();
    for checkpoint in [false, true] {
        if checkpoint {
            db.checkpoint().unwrap();
        }
        db.simulate_crash();
        Database::force_unlock(&path).unwrap();
        db = Database::open_path(&path).unwrap();
        // a PostgreSQL session cannot read the date, and reads the rest
        let refused = db.query("SELECT d FROM t").unwrap_err().to_string();
        assert!(refused.contains("MySQL zero date"), "{refused}");
        assert_eq!(
            db.query("SELECT d FROM t WHERE id = 2").unwrap(),
            [vec![Value::Date(18_263)]]
        );
        db.execute("SET sql_mode=''").unwrap();
        assert_eq!(
            db.query("SELECT n, s, d, dt FROM t WHERE id = 1").unwrap(),
            [vec![
                Value::Int(0),
                Value::text(""),
                Value::ZeroDate,
                Value::ZeroTimestamp,
            ]]
        );
        assert_eq!(
            db.query("SELECT id FROM t WHERE d = '0000-00-00'").unwrap(),
            [vec![Value::Int(1)]]
        );
        assert_eq!(
            db.query("SELECT id FROM t WHERE d = '2020-01-02'").unwrap(),
            [vec![Value::Int(2)]]
        );
        assert_eq!(quarantine_files(&wal), 0);
    }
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
pub(crate) fn sql_record(sql: &str) -> Vec<u8> {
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
/// The statement WAL fixture comes from 9.1.0. The newer UPDATEs use
/// keyed WAL, and recovery does not need the original compaction order.
#[test]
fn vacuum_preserves_rows_after_replaying_910_wal() {
    let dir = tempfile::tempdir().unwrap();
    let (path, wal) = copy_910_log("embedded-910-wal-generated-do", dir.path());
    let mut db = Database::open_path(&path).unwrap();
    let rows = "SELECT id, n, g FROM t ORDER BY id";
    assert_eq!(
        db.query(rows).unwrap(),
        [(1, 11, 22), (2, 17, 34), (3, 18, 36)].map(triple)
    );
    check_generated_index(&mut db, 34, &[vec![Value::Int(2)]]);

    db.engine_mut().set_mvcc_inplace(true);
    db.engine_mut().set_autovacuum(false);
    // The two UPDATEs in the old log leave two reclaimable versions.
    assert_eq!(db.engine_mut().vacuum_pass(true).rows_reclaimed, 2);
    db.execute("UPDATE t SET n = n + 10 WHERE id = 1").unwrap();
    let before = hot_location(&db, 2);
    let bytes = wal_chunks(&wal);
    assert_eq!(db.engine_mut().vacuum_pass(false).rows_reclaimed, 3);
    let after = hot_location(&db, 2);
    assert!(after.0 < before.0);
    assert_eq!(after.1, before.1);
    assert_eq!(wal_chunks(&wal), bytes);
    db.execute("UPDATE t SET n = n + 2 WHERE g = 34").unwrap();
    check_vacuum_upgrade_rows(&mut db, &wal);
    db.simulate_crash();

    assert_vacuum_upgrade_wal(&wal);
    Database::force_unlock(&path).unwrap();
    let mut db = Database::open_path(&path).unwrap();
    check_vacuum_upgrade_rows(&mut db, &wal);
    db.checkpoint().unwrap();
    drop(db);
    let mut db = Database::open_path(&path).unwrap();
    check_vacuum_upgrade_rows(&mut db, &wal);
}

fn triple((id, n, g): (i32, i32, i32)) -> Vec<Value<'static>> {
    vec![Value::Int(id), Value::Int(n), Value::Int(g)]
}

fn hot_location(db: &Database, id: i32) -> (usize, spg_storage::row_header::RowId) {
    let table = db.engine().catalog().get("t").unwrap();
    let position = table
        .rows()
        .iter()
        .zip(table.headers())
        .position(|(row, header)| {
            row.values[0] == Value::Int(id) && header.xmax == spg_storage::row_header::XMAX_ALIVE
        })
        .unwrap();
    (position, table.rowids()[position])
}

fn wal_chunks(wal: &Path) -> Vec<Vec<u8>> {
    spg_embedded::sorted_wal_chunks(wal)
        .unwrap()
        .iter()
        .map(|p| std::fs::read(p).unwrap())
        .collect()
}

fn assert_vacuum_upgrade_wal(wal: &Path) {
    use spg_storage::keyed_redo::{KeyedChange, decode_keyed_changes};

    let changes: Vec<_> = wal_chunks(wal)
        .iter()
        .flat_map(|bytes| spg_embedded::parse_wal_records(bytes).unwrap())
        .filter(|record| record.type_byte == 0x16)
        .flat_map(|record| decode_keyed_changes(record.sql).unwrap())
        .collect();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[1].table, "t");
    assert_eq!(
        changes[1].changes,
        [KeyedChange::Update {
            key: vec![Value::Int(2)],
            row: triple((2, 19, 38)),
        }]
    );
}

fn check_generated_index(db: &mut Database, key: i64, expected: &[Vec<Value<'static>>]) {
    let lookup = format!("SELECT id FROM t WHERE g = {key}");
    let plan = db.explain(&lookup).unwrap().join("\n");
    assert!(plan.contains("t_g_idx"), "{plan}");
    assert_eq!(db.query(&lookup).unwrap(), expected);
}

fn check_vacuum_upgrade_rows(db: &mut Database, wal: &Path) {
    assert_eq!(
        db.query("SELECT id, n, g FROM t ORDER BY id").unwrap(),
        [(1, 21, 42), (2, 19, 38), (3, 18, 36)].map(triple)
    );
    check_generated_index(db, 38, &[vec![Value::Int(2)]]);
    check_generated_index(db, 34, &[]);
    assert_eq!(quarantine_files(wal), 0);
}

#[test]
fn autovacuum_preserves_new_wide_writes_after_replaying_910_wal() {
    let dir = tempfile::tempdir().unwrap();
    let (path, wal) = copy_910_log("embedded-910-wal-generated-do", dir.path());
    let mut db = Database::open_path(&path).unwrap();
    db.engine_mut().set_mvcc_inplace(true);
    db.engine_mut().set_autovacuum(true);
    db.engine_mut().set_autovacuum_inline(true);
    for sql in [
        "CREATE TABLE wide (id int PRIMARY KEY, n int, payload text)",
        "INSERT INTO wide SELECT id, 1, repeat('w', 4000) FROM generate_series(1, 500) AS s(id)",
        "UPDATE wide SET n = n + 1",
    ] {
        db.execute(sql).unwrap();
    }
    assert_eq!(db.engine().catalog().get("wide").unwrap().dead_rows(), 500);
    db.execute("UPDATE wide SET n = n + 1").unwrap();
    let table = db.engine().catalog().get("wide").unwrap();
    assert_eq!(table.row_count(), 500);
    assert_eq!(table.dead_rows(), 0);

    for sql in [
        "UPDATE wide SET n = 4 WHERE id = 1",
        "DELETE FROM wide WHERE id = 2",
        "BEGIN",
        "UPDATE wide SET n = 9 WHERE id = 3",
        "ROLLBACK",
    ] {
        db.execute(sql).unwrap();
    }
    check_wide_rows(&mut db, &wal);
    db.simulate_crash();

    Database::force_unlock(&path).unwrap();
    let mut db = Database::open_path(&path).unwrap();
    check_wide_rows(&mut db, &wal);
}

fn check_wide_rows(db: &mut Database, wal: &Path) {
    let expected: Vec<_> = (1..=500)
        .filter(|&id| id != 2)
        .map(|id| {
            vec![
                Value::Int(id),
                Value::Int(if id == 1 { 4 } else { 3 }),
                Value::text("w".repeat(4000)),
            ]
        })
        .collect();
    assert_eq!(
        db.query("SELECT * FROM wide ORDER BY id").unwrap(),
        expected
    );
    assert_eq!(
        db.query("SELECT * FROM wide WHERE id = 1").unwrap(),
        [expected[0].clone()]
    );
    let deleted = db.query("SELECT * FROM wide WHERE id = 2").unwrap();
    assert_eq!(deleted.len(), 0, "{deleted:?}");
    check_generated_index(db, 34, &[vec![Value::Int(2)]]);
    assert_eq!(quarantine_files(wal), 0);
}
