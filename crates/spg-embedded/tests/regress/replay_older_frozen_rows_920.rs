//! 9.2.0 — a log 9.1.0 left whose statements read and wrote rows a freeze
//! had moved to a cold segment, replayed over the checkpoint and the
//! segment it left with it. `embedded-910-wal-frozen-rows` was recorded by
//! spg-embedded 9.1.0 with `SPG_WAL_ROW_REDO=0`, its process aborted after
//!
//! ```text
//!   CREATE TABLE t (id int PRIMARY KEY, v text)
//!   CREATE TABLE copied (id int, v text)
//!   INSERT INTO t VALUES (1, 'a'), (2, 'b'), (3, 'c'), (4, 'd'), (5, 'e'), (6, 'f')
//!   freeze_oldest_to_cold("t", "t_pkey", 5), checkpoint()
//!   INSERT INTO copied SELECT id, v FROM t
//!   UPDATE t SET v = 'a2' WHERE id = 1
//!   UPDATE t SET v = 'b2' WHERE v = 'b'
//!   DELETE FROM t WHERE id = 3
//!   DELETE FROM t WHERE v = 'd'
//! ```
//!
//! The rows expected are those 9.1.0 answered before it stopped.

use std::path::Path;

use spg_embedded::Database;
use spg_storage::Value;

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}

fn answers(db: &mut Database) {
    for (sql, rows) in [
        (
            "SELECT id, v FROM t ORDER BY id",
            &[(1, "a2"), (2, "b2"), (5, "e"), (6, "f")][..],
        ),
        (
            "SELECT id, v FROM copied ORDER BY id",
            &[(1, "a"), (2, "b"), (3, "c"), (4, "d"), (5, "e"), (6, "f")],
        ),
        ("SELECT id, v FROM t WHERE id = 1", &[(1, "a2")]),
        ("SELECT id, v FROM t WHERE id = 5", &[(5, "e")]),
        ("SELECT id, v FROM t WHERE id = 3", &[]),
    ] {
        let want: Vec<_> = rows
            .iter()
            .map(|(id, v)| vec![Value::Int(*id), Value::text(*v)])
            .collect();
        assert_eq!(db.query(sql).unwrap(), want, "{sql}");
    }
}

#[test]
fn a_910_log_over_frozen_rows_replays_to_what_910_answered() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/embedded-910-wal-frozen-rows");
    let dir = tempfile::tempdir().unwrap();
    copy(&fixture, dir.path());
    let path = dir.path().join("d.spgdb");
    for _ in 0..2 {
        let mut db = Database::open_path(&path).unwrap();
        answers(&mut db);
        db.checkpoint().unwrap();
    }
}
