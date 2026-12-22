//! A row count that is an expression, in what 9.1.0 logged and stored. It
//! evaluated the counts of an INSERT, UPDATE or DELETE before anything ran,
//! and those of a query in a routine's body not at all.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn replay(e: &mut Engine, sql: &str) -> String {
    e.replay_as_older_release(true);
    let out = spg_engine::replaying_committed(|| run(e, sql));
    e.replay_as_older_release(false);
    out
}

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE p (a int)",
        "INSERT INTO p VALUES (1), (2), (3)",
        "CREATE TABLE t (x text, n int)",
        "INSERT INTO t VALUES ('a', 1), ('b', 2)",
        "CREATE TABLE z (x text, a int)",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e
}

const WRITES_OVER_100: &str = "CREATE FUNCTION fw(i int) RETURNS int LANGUAGE plpgsql AS $$ \
     BEGIN IF i > 100 THEN INSERT INTO z VALUES ('w', i); END IF; RETURN i + 1; END $$";

/// Each statement's rows in `z` as 9.1.0 left them, the first two calling a
/// function that writes for other arguments.
#[test]
fn an_older_statement_limits_what_910_limited() {
    for (sql, want) in [
        (
            "INSERT INTO z SELECT 'w', fw(d.a) FROM (SELECT a FROM p ORDER BY a LIMIT (SELECT 2)) d",
            "w|2\nw|3",
        ),
        (
            "INSERT INTO z SELECT t.x, fw(d.a) FROM t, \
             LATERAL (SELECT a FROM p ORDER BY a LIMIT (SELECT 1)) d",
            "a|2\nb|2",
        ),
        ("INSERT INTO z SELECT 'q', g FROM fq(1) g", "q|1\nq|2\nq|3"),
        ("INSERT INTO z SELECT 's', fs()", "s|3"),
        ("INSERT INTO z SELECT 'o', fo()", "o|3"),
        ("INSERT INTO z SELECT 'u', fu()", "u|4"),
        (
            "INSERT INTO z SELECT 'c', d.a FROM (WITH c AS (SELECT a FROM p) \
             SELECT a FROM c ORDER BY a LIMIT (SELECT 1)) d",
            "c|1",
        ),
    ] {
        let mut e = engine();
        for routine in [
            WRITES_OVER_100,
            "CREATE FUNCTION fq(k int) RETURNS SETOF int LANGUAGE plpgsql AS $$ \
             BEGIN RETURN QUERY SELECT a FROM p ORDER BY a LIMIT k; END $$",
            "CREATE FUNCTION fs() RETURNS bigint LANGUAGE sql AS $$ \
             SELECT count(*) FROM (SELECT a FROM p LIMIT (SELECT 1)) d $$",
            "CREATE FUNCTION fo() RETURNS bigint LANGUAGE sql AS $$ \
             SELECT count(*) FROM (SELECT a FROM p OFFSET (SELECT 1)) d $$",
            "CREATE FUNCTION fu() RETURNS bigint LANGUAGE sql AS $$ SELECT count(*) \
             FROM (SELECT 7 AS a UNION ALL (SELECT a FROM p LIMIT (SELECT 1))) d $$",
        ] {
            assert_eq!(replay(&mut e, routine), "", "{routine}");
        }
        assert_eq!(replay(&mut e, sql), "", "{sql}");
        assert_eq!(
            run(&mut e, "SELECT x, a FROM z ORDER BY 1, 2"),
            want,
            "{sql}"
        );
    }
}

/// 9.1.0 left a count under DISTINCT ON alone, so its subquery gave each row.
#[test]
fn an_older_statement_refuses_what_910_did_not_limit() {
    let sql = "INSERT INTO z SELECT DISTINCT ON \
               ((SELECT a FROM p ORDER BY a DESC LIMIT (SELECT 1))) t.x, 1 FROM t";
    let mut e = engine();
    let refused = replay(&mut e, sql);
    let why = "more than one row returned by a subquery used as an expression";
    assert!(refused.ends_with(why), "{refused}");
    // this release, as PostgreSQL 18.6, limits it to one row
    assert_eq!(run(&mut e, sql), "");
    assert_eq!(run(&mut e, "SELECT count(*) FROM z"), "1");
}

/// A function 9.1.0 stored, called by a client: its handler names the
/// SQLSTATE PostgreSQL 18.6 raises.
#[test]
fn an_older_body_handles_a_count_over_a_column_by_its_sqlstate() {
    let mut e = engine();
    let f = "CREATE FUNCTION f() RETURNS text LANGUAGE plpgsql AS $$ DECLARE k int; \
             BEGIN SELECT a INTO k FROM p LIMIT a; RETURN 'ran'; \
             EXCEPTION WHEN invalid_column_reference THEN RETURN SQLSTATE; END $$";
    assert_eq!(replay(&mut e, f), "");
    assert_eq!(run(&mut e, "SELECT f()"), "42P10");
}
