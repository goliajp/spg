//! 9.2.0 — a checkpoint 9.1.0 wrote and the log after it keep every date and
//! timestamp, and the indexes on them, now that a row body marks such cells.
//!
//! The fixture (`replay-resolution/embedded-910-temporal`) is what
//! spg-embedded 9.1.0 left when its process ended without the Drop, after
//!
//! ```text
//!   CREATE TABLE t (id int PRIMARY KEY, d date, at timestamptz, ts timestamp, note text)
//!   CREATE INDEX t_d ON t (d)
//!   INSERT INTO t VALUES … the first six rows of T below
//!   CREATE TABLE u (d date PRIMARY KEY, ts timestamp DEFAULT '2001-02-03 04:05:06')
//!   INSERT INTO u VALUES ('2024-02-29', NULL), ('1969-12-31', '1999-12-31 23:59:59.5')
//!   (checkpoint; what follows is logged as rows)
//!   INSERT INTO t VALUES (7, '2024-02-29', '2024-03-01 00:00:00+00', NULL, 'seven')
//!   INSERT INTO u (d) VALUES ('0044-03-15')
//!   UPDATE u SET ts = '2024-02-29 12:00:00' WHERE d = '2024-02-29'
//!   UPDATE u SET ts = '1970-01-01' WHERE d = '1969-12-31'
//!   DELETE FROM u WHERE d = '2024-02-29'
//! ```
//!
//! The rows below are what 9.1.0 read, before its process ended and when it
//! opened a copy of these files.

use spg_embedded::Database;
use spg_storage::Value;
use std::path::Path;

const T: &[&str] = &[
    "1|2024-02-29|2024-02-29 01:02:03.456789+00|1969-12-31 23:59:59|one",
    "2|-|-|2000-01-01 00:00:00|two",
    "3|1969-12-31|1970-01-01 00:00:00+00|-|three",
    "4|0001-01-01|-|infinity|four",
    "5|2024-02-29|-|2024-02-29 00:00:00|five",
    "6|2030-01-01|-|-|six",
    "7|2024-02-29|2024-03-01 00:00:00+00|-|seven",
];

fn lines(db: &mut Database, sql: &str) -> Vec<String> {
    let rows = db.query(sql).unwrap();
    let cell = |v: &Value<'_>| match v {
        Value::Null => "-".to_string(),
        Value::Int(n) => n.to_string(),
        Value::Text(s) => s.to_string(),
        other => panic!("{sql}: {other:?}"),
    };
    rows.iter()
        .map(|r| r.iter().map(cell).collect::<Vec<_>>().join("|"))
        .collect()
}

fn check(db: &mut Database) {
    let all = "SELECT id, d::text, at::text, ts::text, note FROM t ORDER BY id";
    assert_eq!(lines(db, all), T);
    let by_date = "SELECT note FROM t WHERE d = DATE '2024-02-29'";
    let plan = db.explain(by_date).unwrap().join("\n");
    assert!(plan.contains("t_d"), "{plan}");
    let mut found = lines(db, by_date);
    found.sort_unstable();
    assert_eq!(found, ["five", "one", "seven"]);
    assert_eq!(
        lines(db, "SELECT d::text, ts::text FROM u ORDER BY d"),
        [
            "0044-03-15|2001-02-03 04:05:06",
            "1969-12-31|1970-01-01 00:00:00"
        ]
    );
    let by_key = "SELECT ts::text FROM u WHERE d = DATE '1969-12-31'";
    assert_eq!(lines(db, by_key), ["1970-01-01 00:00:00"]);
}

#[test]
fn replay_910_dates_preserve_committed_results() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/embedded-910-temporal");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("d.spgdb");
    let wal = dir.path().join("d.spgdb.wal");
    std::fs::copy(fixture.join("d.spgdb"), &path).unwrap();
    std::fs::create_dir(&wal).unwrap();
    for entry in std::fs::read_dir(fixture.join("d.spgdb.wal")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), wal.join(entry.file_name())).unwrap();
    }
    {
        let mut db = Database::open_path(&path).unwrap();
        check(&mut db);
        db.checkpoint().unwrap();
    }
    check(&mut Database::open_path(&path).unwrap());
}
