//! 9.2.0 — the writes 9.1.0 made to rows of the cold tier, from its log.
//!
//! `xtests/upgrade-fixtures/cold-writes-910` is what spg-embedded 9.1.0 left
//! when its process ended without the Drop, `rows` as it logs by default and
//! `statements` with `SPG_WAL_ROW_REDO=0`, after
//!
//! ```text
//!   CREATE TABLE p (id int PRIMARY KEY, code int, note text)
//!   INSERT INTO p VALUES (1,10,'a'),(2,20,'b'),(3,10,'c'),(4,NULL,'d'),
//!     (5,20,'e'),(6,30,'f'),(7,40,'g'),(8,50,'h')
//!   CREATE TABLE q (id int PRIMARY KEY, v int)
//!   INSERT INTO q VALUES (1, 10), (2, 20), (3, 30), (4, 40)
//!   (three freezes of p, of two rows each, one of q, of three, and a checkpoint)
//!   UPDATE p SET note = 'A' WHERE id = 1
//!   UPDATE p SET code = code + 1 WHERE id = 1
//!   DELETE FROM p WHERE id = 2
//!   UPDATE p SET note = 'C' WHERE code = 10
//!   DELETE FROM p WHERE code IS NULL
//!   BEGIN
//!   UPDATE p SET code = 0 WHERE id = 5
//!   DELETE FROM p WHERE note = 'f'
//!   INSERT INTO p VALUES (9, 90, 'i')
//!   UPDATE p SET note = 'H' WHERE id = 8
//!   COMMIT
//!   BEGIN
//!   UPDATE q SET v = 99 WHERE id = 1
//!   ROLLBACK
//!   DO $$ BEGIN UPDATE q SET v = v + 1 WHERE id = 2; END $$
//!   DELETE FROM q WHERE v = 30
//! ```
//!
//! The rows below are what 9.1.0 read before its process ended. Its row log
//! holds each freeze as a delete of hot rows, after the snapshot that has
//! them in the cold tier, and an UPDATE of a cold row as an insert of the
//! row, so reading its own log back 9.1.0 lost rows 7 and 8 of `p` and 4 of
//! `q` and had row 1 twice.

use spg_embedded::Database;
use spg_storage::Value;
use std::path::Path;

pub(super) fn copy_tree(from: &Path, to: &Path) {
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

/// Every row 9.1.0 committed, by a scan and by its key.
fn check(db: &mut Database, log: &str) {
    let p = [
        (1, 11, "A"),
        (3, 10, "C"),
        (5, 0, "e"),
        (7, 40, "g"),
        (8, 50, "H"),
        (9, 90, "i"),
    ]
    .map(|(id, code, note)| vec![Value::Int(id), Value::Int(code), Value::text(note)]);
    let q = [(1, 10), (2, 21), (4, 40)].map(|(id, v)| vec![Value::Int(id), Value::Int(v)]);
    for (table, rows) in [("p", &p[..]), ("q", &q[..])] {
        let all = format!("SELECT * FROM {table} ORDER BY id");
        assert_eq!(db.query(&all).unwrap(), rows, "{log}");
        for id in 1..=9 {
            let by_key = format!("SELECT * FROM {table} WHERE id = {id}");
            let want: Vec<_> = (rows.iter()).filter(|r| r[0] == Value::Int(id)).collect();
            let got = db.query(&by_key).unwrap();
            assert_eq!(got.iter().collect::<Vec<_>>(), want, "{log}: {by_key}");
        }
    }
}

#[test]
fn replay_910_cold_writes_preserves_committed_results() {
    for log in ["statements", "rows"] {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../xtests/upgrade-fixtures/cold-writes-910")
            .join(log);
        let dir = tempfile::tempdir().unwrap();
        copy_tree(&fixture, dir.path());
        let path = dir.path().join("d.spgdb");
        {
            let mut db = Database::open_path(&path).unwrap();
            check(&mut db, log);
            db.checkpoint().unwrap();
        }
        check(&mut Database::open_path(&path).unwrap(), log);
    }
}

/// `unchecked` is the same as `statements` after these, over four rows in
/// each of `p (id int PRIMARY KEY, code int, note text)`, `q` and `r
/// (id int PRIMARY KEY, v int)`, the first two of each cold, and one in `c
/// (id int PRIMARY KEY, pid int REFERENCES p (id))`:
///
/// ```text
///   INSERT INTO p VALUES (1, 50, 'again')
///   UPDATE p SET code = code + 1
///   DELETE FROM p WHERE id = 2
///   DO $$ BEGIN EXECUTE 'TRUNCATE q'; INSERT INTO q VALUES (9, 90); END $$
///   UPDATE r SET v = 11 WHERE v = 10
///   DELETE FROM r
/// ```
///
/// 9.1.0 did not check a cold row's key or references, and left the cold rows
/// out of a statement without a WHERE and of one by `v`, which has an index.
/// What it committed stays so.
#[test]
fn replay_910_unchecked_cold_writes_preserves_committed_results() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/cold-writes-910/unchecked");
    let dir = tempfile::tempdir().unwrap();
    copy_tree(&fixture, dir.path());
    let mut db = Database::open_path(dir.path().join("d.spgdb")).unwrap();
    for (table, want) in [
        ("p", "(1,10,a) (1,51,again) (3,31,c) (4,41,d)"),
        ("q", "(1,10) (2,20) (9,90)"),
        ("r", "(1,10) (2,20)"),
        ("c", "(1,2)"),
    ] {
        let sql = format!("SELECT string_agg(t::text, ' ' ORDER BY t::text) FROM {table} t");
        assert_eq!(
            db.query(&sql).unwrap(),
            [vec![Value::text(want)]],
            "{table}"
        );
    }
}
