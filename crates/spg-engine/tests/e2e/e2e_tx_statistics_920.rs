//! 9.2.0 — the statistics a transaction gathers, and those a renamed or
//! dropped column takes along, are the transaction's own: a ROLLBACK, or a
//! ROLLBACK TO an earlier savepoint, takes them back. An ANALYZE that finds
//! no rows leaves the statistics as they were. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const DISTINCT: &str =
    "SELECT string_agg(attname || ' ' || n_distinct, ', ') FROM pg_stats WHERE tablename = 'sa'";

fn analysed() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE sa (a int)",
        "INSERT INTO sa SELECT g % 5 FROM generate_series(1, 20) g",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

#[track_caller]
fn steps(e: &mut Engine, steps: &[(&str, &str)]) {
    for (sql, want) in steps {
        e.execute(sql).unwrap();
        assert_eq!(run(e, DISTINCT), *want, "after {sql}");
    }
}

#[test]
fn a_rollback_takes_the_statistics_back() {
    let none = "";
    steps(
        &mut analysed(),
        &[
            ("BEGIN", none),
            ("ANALYZE sa", "a -0.25"),
            ("ROLLBACK", none),
            ("BEGIN", none),
            ("SAVEPOINT s", none),
            ("ANALYZE sa", "a -0.25"),
            ("ROLLBACK TO s", none),
            ("ANALYZE sa", "a -0.25"),
            ("SAVEPOINT s2", "a -0.25"),
            ("ALTER TABLE sa RENAME a TO z", "z -0.25"),
            ("ROLLBACK TO s2", "a -0.25"),
            ("SAVEPOINT s3", "a -0.25"),
            ("ALTER TABLE sa RENAME a TO y", "y -0.25"),
            ("RELEASE s3", "y -0.25"),
            ("ROLLBACK TO s2", "a -0.25"),
            ("COMMIT", "a -0.25"),
            ("BEGIN", "a -0.25"),
            ("ALTER TABLE sa ADD b int", "a -0.25"),
            ("ALTER TABLE sa DROP a", none),
            ("ROLLBACK", "a -0.25"),
            // a column of the same name starts with none
            ("BEGIN", "a -0.25"),
            ("ALTER TABLE sa DROP a", none),
            ("ALTER TABLE sa ADD a int", none),
            ("COMMIT", none),
        ],
    );
}

#[test]
fn an_empty_table_keeps_what_it_had() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE sa (a int, b text)").unwrap();
    steps(
        &mut e,
        &[
            ("ANALYZE sa", ""),
            ("INSERT INTO sa VALUES (1, null)", ""),
            ("ANALYZE sa", "a -1, b 0"),
            ("DELETE FROM sa", "a -1, b 0"),
            ("ANALYZE sa", "a -1, b 0"),
        ],
    );
}
