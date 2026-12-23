//! Logs and an image 9.1.0 left, whose texts call `position(a, b)` for
//! `POSITION(a IN b)`, in each of the spellings bare, quoted and
//! `pg_catalog.`. 9.1.0 answered 3 for `hello` and 4 for `pool` throughout.

use spg_embedded::Database;

use crate::replay_older_release_log_920::{quarantine_files, text};

fn answers_as_910(db: &mut Database) {
    for s in ["b", "q", "c"] {
        for (sql, want) in [
            (
                format!("SELECT string_agg(id || ':' || n, ',' ORDER BY id) FROM r_{s}"),
                "1:3,2:4,3:3",
            ),
            (format!("SELECT x::text FROM c_{s}"), "3"),
            (
                format!("SELECT string_agg(id || ':' || p, ',' ORDER BY id) FROM m_{s}"),
                "1:3,2:4",
            ),
            (
                format!("SELECT string_agg(a || g, ',') FROM g_{s}"),
                "hello3",
            ),
            (
                format!("SELECT id::text FROM u_{s} WHERE position('l' IN a) = 4"),
                "2",
            ),
            (
                format!(
                    "SELECT (position('POSITION((' IN pg_get_indexdef('u_{s}_e'::regclass)) > 0)::text"
                ),
                "true",
            ),
        ] {
            assert_eq!(text(db, &sql), want, "{sql}");
        }
    }
    for (sql, want) in [
        ("SELECT string_agg(id || ':' || n, ',') FROM d_b", "1:3"),
        ("SELECT string_agg(id || ':' || p, ',') FROM v_b", "1:3,2:4"),
        ("SELECT f_b('hello')::text", "3"),
        (
            "SELECT prosrc FROM pg_proc WHERE proname = 'f_b'",
            "select POSITION(('l') IN ( s))",
        ),
    ] {
        assert_eq!(text(db, sql), want, "{sql}");
    }
}

fn takes_rows_as_910(db: &mut Database) {
    let one = |db: &mut Database, sql: &str| text(db, sql);
    assert_eq!(
        one(db, "INSERT INTO d_b (id) VALUES (2) RETURNING n::text"),
        "3"
    );
    db.execute("INSERT INTO ck VALUES ('hello')").unwrap();
    assert!(db.execute("INSERT INTO ck VALUES ('lxxxx')").is_err());
    for s in ["b", "q", "c"] {
        let sql = format!("INSERT INTO g_{s} VALUES ('pool') RETURNING g::text");
        assert_eq!(one(db, &sql), "4");
        assert!(
            db.execute(&format!("INSERT INTO u_{s} VALUES (3, 'xxl')"))
                .is_err()
        );
        db.execute(&format!("REFRESH MATERIALIZED VIEW m_{s}"))
            .unwrap();
        let sql = format!("SELECT string_agg(p::text, ',' ORDER BY id) FROM m_{s}");
        assert_eq!(one(db, &sql), "3,4");
    }
}

fn copied(fixture: &str, to: &std::path::Path) -> std::path::PathBuf {
    let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/position-910")
        .join(fixture);
    let log = to.join("d.spgdb.wal");
    std::fs::create_dir(&log).unwrap();
    for entry in std::fs::read_dir(from.join("d.spgdb.wal")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), log.join(entry.file_name())).unwrap();
    }
    let path = to.join("d.spgdb");
    if from.join("d.spgdb").exists() {
        std::fs::copy(from.join("d.spgdb"), &path).unwrap();
    }
    path
}

fn upgraded(fixture: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = copied(fixture, dir.path());
    for checkpoint in [false, true] {
        let mut db = Database::open_path(&path).unwrap();
        answers_as_910(&mut db);
        assert_eq!(quarantine_files(&dir.path().join("d.spgdb.wal")), 0);
        if checkpoint {
            db.checkpoint().unwrap();
        }
    }
    let mut db = Database::open_path(&path).unwrap();
    answers_as_910(&mut db);
    takes_rows_as_910(&mut db);
}

#[test]
fn replay_910_position_calls_with_rows_logged() {
    upgraded("emb-wal");
}

#[test]
fn replay_910_position_calls_with_statements_logged() {
    upgraded("emb-wal-statements");
}

#[test]
fn replay_910_position_calls_from_an_image() {
    upgraded("emb-ckpt");
}

/// What an older body runs is read by that release's rule, so no plan of it
/// may answer for a client's statement of the same text.
#[test]
fn an_older_bodys_texts_leave_no_plan() {
    let dir = tempfile::tempdir().unwrap();
    let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/position-910/pg-ckpt/d.spgdb");
    let path = dir.path().join("d.spgdb");
    std::fs::copy(from, &path).unwrap();
    let mut db = Database::open_path(&path).unwrap();
    let before = db.engine().plan_cache().len();
    let executed = "select \"position\"('l', 'hello') as p";
    for (call, want) in [
        ("g()::text", "3"),
        ("h()::text", "3"),
        ("callq()::text", "3"),
        ("ecfg(1)::text", "3"),
        ("h_q('hello')::text", "3"),
    ] {
        assert_eq!(text(&mut db, &format!("SELECT {call}")), want, "{call}");
    }
    let bodies = db
        .query("SELECT prosrc FROM pg_proc WHERE proname IN ('g', 'h', 'callq', 'ecfg', 'h_q')")
        .unwrap();
    assert_eq!(bodies.len(), 5);
    let cache = db.engine().plan_cache();
    for body in &bodies {
        let spg_embedded::Value::Text(body) = &body[0] else {
            panic!("{body:?}");
        };
        assert!(cache.get_snapshot(body).is_none(), "{body}");
    }
    assert!(cache.get_snapshot(executed).is_none());
    assert_eq!(cache.len(), before);
    assert_eq!(
        text(&mut db, &format!("SELECT p::text FROM ({executed}) x")),
        "0"
    );
}

/// 9.1.0's own statements, replayed from its log, leave none either.
#[test]
fn an_older_logs_statements_leave_no_plan() {
    let dir = tempfile::tempdir().unwrap();
    let path = copied("emb-wal-statements", dir.path());
    let db = Database::open_path(&path).unwrap();
    assert_eq!(db.engine().plan_cache().len(), 0);
}
