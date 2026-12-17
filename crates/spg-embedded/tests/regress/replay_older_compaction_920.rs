//! 9.2.0 — a `COMPACT COLD SEGMENTS` in a log 9.1.0 wrote runs again when the
//! log is replayed, and the rows it merges are the ones 9.1.0 had.
//!
//! The statement alone writes no log record, but 9.1.0 logged it inside a
//! transaction when a comment stood before it, and as part of a `DO` block.
//! `xtests/upgrade-fixtures/cold-compaction-910` is what spg-embedded 9.1.0
//! left when its process ended without the Drop, run with
//! `SPG_WAL_ROW_REDO=0`, after
//!
//! ```text
//!   CREATE TABLE t (id int PRIMARY KEY, at timestamp, note text)
//!   INSERT INTO t VALUES (1, '2024-02-29 12:00:00', 'one'), (2, NULL, 'two'),
//!     (3, '1969-12-31', 'three'), (4, '2000-01-01', 'four')
//!   CREATE TABLE u (id int PRIMARY KEY, v int)
//!   INSERT INTO u VALUES (1, 10), (2, 20), (3, 30), (4, 40)
//!   (two freezes of each table, of two rows each, and a checkpoint)
//!   INSERT INTO t VALUES (5, '2030-01-01', 'five')
//!   BEGIN
//!   /* c */ COMPACT COLD SEGMENTS
//!   UPDATE t SET note = 'ONE' WHERE id = 1
//!   COMMIT
//!   DO $$ BEGIN EXECUTE 'COMPACT COLD SEGMENTS'; UPDATE u SET v = v + 1 WHERE id = 2; END $$
//!   COMPACT COLD SEGMENTS
//!   UPDATE t SET note = 'THREE' WHERE id = 3
//! ```
//!
//! The rows below are what 9.1.0 read, before its process ended and when it
//! opened a copy of these files.

use spg_embedded::Database;
use spg_storage::Value;
use std::path::Path;

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// Every row, found by its key.
fn check(db: &mut Database) {
    let rows = [
        (1, Some("2024-02-29 12:00:00"), "ONE"),
        (2, None, "two"),
        (3, Some("1969-12-31 00:00:00"), "THREE"),
        (4, Some("2000-01-01 00:00:00"), "four"),
        (5, Some("2030-01-01 00:00:00"), "five"),
    ]
    .map(|(id, at, note)| {
        let at = at.map_or(Value::Null, Value::text);
        vec![Value::Int(id), at, Value::text(note)]
    });
    for (id, row) in (1..).zip(rows) {
        let by_key = format!("SELECT id, at::text, note FROM t WHERE id = {id}");
        assert_eq!(db.query(&by_key).unwrap(), [row]);
    }
    for (id, v) in [(1, 10), (2, 21), (3, 30), (4, 40)] {
        let by_key = format!("SELECT v FROM u WHERE id = {id}");
        assert_eq!(db.query(&by_key).unwrap(), [vec![Value::Int(v)]]);
    }
}

#[test]
fn replay_910_compaction_preserves_committed_results() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/cold-compaction-910");
    let dir = tempfile::tempdir().unwrap();
    copy_tree(&fixture, dir.path());
    let path = dir.path().join("d.spgdb");
    {
        let mut db = Database::open_path(&path).unwrap();
        check(&mut db);
        let all = "SELECT string_agg(note, ' ' ORDER BY id) FROM t";
        let notes = [vec![Value::text("ONE two THREE four five")]];
        assert_eq!(db.query(all).unwrap(), notes);
        // each table's two segments are one, still in 9.1.0's layout
        let catalog = db.engine().catalog();
        assert_eq!(catalog.cold_segment_ids_global(), [4, 5]);
        for id in [4, 5] {
            assert_eq!(catalog.cold_segment(id).unwrap().codec_version(), 47);
        }
        db.checkpoint().unwrap();
    }
    check(&mut Database::open_path(&path).unwrap());
}
