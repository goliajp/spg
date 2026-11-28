//! 9.2.0 — what a DO block's COMMITs kept survives a crash of the embedded
//! engine: a DO that ended its transactions and succeeded, one that
//! committed table and rows before a ROLLBACK, and one that failed after
//! its COMMIT, which keeps what it committed as PostgreSQL does.

mod common;

use spg_embedded::Database;

const STATE: [(&str, &str); 3] = [
    (
        "SELECT string_agg(a::text, ',' ORDER BY a) FROM t",
        "1,3,11",
    ),
    ("SELECT string_agg(b::text, ',') FROM t2", "1"),
    ("SELECT string_agg(c::text, ',') FROM t3", "1"),
];

fn answer(db: &mut Database, sql: &str) -> String {
    let rows = db.query(sql).unwrap();
    rows.iter()
        .map(|r| spg_engine::eval::value_to_text(&r[0]))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_do_blocks_commits_survive_a_crash() {
    let nanos = crate::common::unique_nanos();
    let dir = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-routine-commit-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("spg.db");
    {
        let mut db = Database::open_path(&db_path).unwrap();
        db.execute("CREATE TABLE t (a int)").unwrap();
        db.execute(
            "DO $$ BEGIN INSERT INTO t VALUES (1); COMMIT; INSERT INTO t VALUES (2); ROLLBACK; \
             INSERT INTO t VALUES (3); END $$",
        )
        .unwrap();
        let late = db.execute(
            "DO $$ BEGIN INSERT INTO t VALUES (11); COMMIT; INSERT INTO t VALUES (12); \
             RAISE EXCEPTION 'late'; END $$",
        );
        assert!(late.is_err(), "{late:?}");
        db.execute(
            "DO $$ BEGIN CREATE TABLE t2 (b int); INSERT INTO t2 VALUES (1); COMMIT; \
             INSERT INTO t2 VALUES (2); ROLLBACK; END $$",
        )
        .unwrap();
        db.execute("DO $$ BEGIN CREATE TABLE t3 (c int); INSERT INTO t3 VALUES (1); END $$")
            .unwrap();
        for (sql, want) in STATE {
            assert_eq!(answer(&mut db, sql), want, "before the crash: {sql}");
        }
        db.simulate_crash();
    }
    Database::force_unlock(&db_path).unwrap();
    let mut db = Database::open_path(&db_path).unwrap();
    for (sql, want) in STATE {
        assert_eq!(answer(&mut db, sql), want, "after the crash: {sql}");
    }
    // the failed DO ran to its COMMIT on replay, and nothing was rejected
    let quarantined = walk(&dir).into_iter().filter(|p| {
        p.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("quarantine-"))
    });
    assert_eq!(quarantined.count(), 0);
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

#[test]
fn a_failed_do_blocks_sequence_values_are_not_handed_out_again_after_a_crash() {
    let nanos = crate::common::unique_nanos();
    let dir = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-routine-sequence-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("spg.db");
    {
        let mut db = Database::open_path(&db_path).unwrap();
        db.execute("CREATE TABLE t (a int)").unwrap();
        db.execute("CREATE SEQUENCE sq").unwrap();
        let late = db.execute(
            "DO $$ BEGIN INSERT INTO t VALUES (1); COMMIT; PERFORM nextval('sq'); \
             PERFORM nextval('sq'); PERFORM nextval('sq'); RAISE EXCEPTION 'late'; END $$",
        );
        assert!(late.is_err(), "{late:?}");
        db.simulate_crash();
    }
    Database::force_unlock(&db_path).unwrap();
    let mut db = Database::open_path(&db_path).unwrap();
    assert_eq!(answer(&mut db, "SELECT nextval('sq')"), "4");
    assert_eq!(
        answer(&mut db, "SELECT string_agg(a::text, ',') FROM t"),
        "1"
    );
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}
