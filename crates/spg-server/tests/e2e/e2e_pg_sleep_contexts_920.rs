//! 9.2.0 — `pg_sleep` sleeps wherever it is evaluated, as on PostgreSQL
//! 18.6: in a CASE condition, a subquery in FROM, a WHERE once a row, a
//! PL/pgSQL `PERFORM` and an SQL function's body, once each row it runs
//! for, and before an error the same statement raises. SPG served only a
//! call the statement-level pass saw, on the write path, so all of these
//! answered at once.

use std::time::{Duration, Instant};

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

/// Run `sql` and check it took about `secs`: at least that long, so it
/// slept, and not twice as long, so it slept once.
fn takes(s: &mut std::net::TcpStream, sql: &str, secs: f64, fails: bool) {
    let t = Instant::now();
    if fails {
        refused(s, sql);
    } else {
        ok(s, sql);
    }
    let took = t.elapsed();
    assert!(
        took >= Duration::from_secs_f64(secs * 0.9),
        "{sql}: {took:?}, expected a sleep of {secs}s"
    );
    assert!(
        took < Duration::from_secs_f64(secs * 1.6 + 0.3),
        "{sql}: {took:?}, slept more than {secs}s"
    );
}

#[test]
fn pg_sleep_sleeps_where_it_is_evaluated() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int)",
        "INSERT INTO t VALUES (1), (2)",
        "CREATE FUNCTION sl() RETURNS int LANGUAGE plpgsql \
         AS $$ BEGIN PERFORM pg_sleep(0.5); RETURN 1; END $$",
        "CREATE FUNCTION sq() RETURNS void LANGUAGE sql AS $$ SELECT pg_sleep(0.5) $$",
        "CREATE FUNCTION slow_fail() RETURNS int LANGUAGE plpgsql \
         AS $$ BEGIN PERFORM pg_sleep(0.5); RAISE EXCEPTION 'late'; END $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, secs) in [
        (
            "SELECT CASE WHEN pg_sleep(0.5) IS NULL THEN 0 ELSE 1 END",
            0.5,
        ),
        ("SELECT 1 FROM (SELECT pg_sleep(0.5)) s", 0.5),
        ("SELECT sl()", 0.5),
        ("SELECT sq()", 0.5),
        ("SELECT pg_sleep(0.2) FROM generate_series(1, 3)", 0.6),
        ("SELECT a FROM t WHERE pg_sleep(0.2) IS NOT NULL", 0.4),
        ("SELECT pg_sleep(0.5)", 0.5),
    ] {
        takes(&mut s, sql, secs, false);
    }
    // the sleep comes before the error, on the read path and, in a
    // transaction, on the write path
    takes(&mut s, "SELECT slow_fail()", 0.5, true);
    ok(&mut s, "BEGIN");
    takes(&mut s, "SELECT slow_fail()", 0.5, true);
    ok(&mut s, "ROLLBACK");
    child.kill().unwrap();
    child.wait().unwrap();
}
