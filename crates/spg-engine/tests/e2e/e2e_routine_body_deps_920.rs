//! 9.2.0 — a relation a SQL-standard routine body reads holds the routine
//! as PostgreSQL 18.6 records it, by the relation the body was bound to
//! and not by the name along the dropping session's search path; CASCADE
//! takes what depends on the routine too, and a temporary table takes the
//! routine when its session ends. A body a release before 9.2.0 logged is
//! of no known form and no rename reaches it. Expected values are
//! PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
            .collect::<Vec<_>>()
            .join(","),
        Ok(_) => String::new(),
        Err(err) => format!("ERROR {err}"),
    }
}

fn run(e: &mut Engine, sqls: &[&str]) {
    for sql in sqls {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
}

const LEFT: &str = "SELECT string_agg(proname, ',' ORDER BY proname) FROM pg_proc \
                    WHERE proname IN ('k', 'k2', 'k3')";

#[test]
fn a_drop_holds_the_relation_the_body_was_bound_to_not_the_path_s() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE TABLE t (v int)",
            "INSERT INTO t VALUES (1), (2)",
            "CREATE FUNCTION k() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM t)",
            "CREATE SCHEMA s",
            "CREATE TABLE s.t (v int)",
            "INSERT INTO s.t VALUES (5)",
            "CREATE FUNCTION k2() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM s.t)",
            "SET search_path = s, public",
        ],
    );
    // the body reads the table it was bound to, whatever the path says now
    assert_eq!(one(&mut e, "SELECT public.k()"), "2");
    let refused = one(&mut e, "DROP TABLE s.t");
    assert!(
        refused.contains("function k2() depends on table t") && !refused.contains("k()"),
        "{refused}"
    );
    let refused = one(&mut e, "DROP TABLE public.t");
    assert!(
        refused.contains("function k() depends on table public.t") && !refused.contains("k2"),
        "{refused}"
    );
    run(
        &mut e,
        &[
            "CREATE FUNCTION public.k3() RETURNS bigint LANGUAGE sql \
             RETURN (SELECT count(*) FROM t)",
            "DROP TABLE s.t CASCADE",
            "RESET search_path",
        ],
    );
    assert_eq!(one(&mut e, LEFT), "k");
    assert_eq!(one(&mut e, "SELECT k()"), "2");
}

#[test]
fn cascade_takes_what_depends_on_the_routine() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE TABLE t (v int)",
            "CREATE FUNCTION k() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM t)",
            "CREATE VIEW uv AS SELECT k() AS n",
            "CREATE TABLE ud (a int, b bigint DEFAULT k())",
            "DROP TABLE t CASCADE",
        ],
    );
    assert_eq!(one(&mut e, LEFT), "NULL");
    assert_eq!(
        one(&mut e, "SELECT count(*) FROM pg_class WHERE relname = 'uv'"),
        "0"
    );
    assert_eq!(
        one(
            &mut e,
            "SELECT count(*) FROM information_schema.columns \
             WHERE table_name = 'ud' AND column_name = 'b' AND column_default IS NOT NULL"
        ),
        "0"
    );
}

/// A permanent routine reading a temporary table goes with the table when
/// its session ends, so a later session in the same slot does not reach
/// its own table of that name through it.
#[test]
fn a_routine_reading_a_temporary_table_ends_with_its_session() {
    let mut e = Engine::new();
    e.set_current_session(916_001);
    run(
        &mut e,
        &[
            "CREATE TEMP TABLE tt (v int)",
            "INSERT INTO tt VALUES (1), (2)",
            "CREATE FUNCTION tf() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM tt)",
            "CREATE FUNCTION tk() RETURNS int LANGUAGE sql RETURN 1",
        ],
    );
    assert_eq!(one(&mut e, "SELECT tf()"), "2");
    e.end_session(916_001);
    e.set_current_session(916_002);
    run(&mut e, &["CREATE TEMP TABLE tt (v int)"]);
    assert_eq!(
        one(
            &mut e,
            "SELECT string_agg(proname, ',' ORDER BY proname) FROM pg_proc \
             WHERE proname IN ('tf', 'tk')"
        ),
        "tk"
    );
    assert!(one(&mut e, "SELECT tf()").starts_with("ERROR"));
}

/// A release before 9.2.0 kept a SQL-standard body as it was written, so
/// one it logged is replayed of no known form: a rename of its table, a
/// move of the table to another schema, and a rename of its type do not
/// reach it.
#[test]
fn a_standard_body_an_older_release_logged_keeps_its_names() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE TABLE t1 (v int)",
            "INSERT INTO t1 VALUES (1), (2)",
            "CREATE TABLE t2 (v int)",
            "INSERT INTO t2 VALUES (3)",
            "CREATE TYPE mood AS ENUM ('a', 'b')",
            "CREATE SCHEMA s5",
        ],
    );
    e.replay_as_older_release(true);
    run(
        &mut e,
        &[
            "CREATE FUNCTION y1() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM t1)",
            "CREATE FUNCTION y2() RETURNS bigint LANGUAGE sql \
             BEGIN ATOMIC SELECT count(*) FROM t2; END",
            "CREATE FUNCTION y3() RETURNS bool LANGUAGE sql RETURN 'a'::mood = 'a'",
        ],
    );
    e.replay_as_older_release(false);
    run(
        &mut e,
        &[
            "ALTER TABLE t1 RENAME TO t1r",
            "ALTER TABLE t2 SET SCHEMA s5",
            "ALTER TYPE mood RENAME TO mood2",
        ],
    );
    for f in ["y1", "y2", "y3"] {
        let got = one(&mut e, &format!("SELECT {f}()"));
        assert!(got.starts_with("ERROR"), "{f}: {got}");
    }
    run(
        &mut e,
        &[
            "CREATE TABLE t1 (v int)",
            "CREATE TABLE t2 (v int)",
            "CREATE TYPE mood AS ENUM ('a')",
        ],
    );
    assert_eq!(one(&mut e, "SELECT y1()"), "0");
    assert_eq!(one(&mut e, "SELECT y2()"), "0");
    assert_eq!(one(&mut e, "SELECT y3()"), "true");
}

/// An empty body answers NULL only for a routine of no result; one
/// declared to return a value, let in with check_function_bodies off,
/// fails when called.
#[test]
fn an_empty_body_answers_nothing_only_for_void() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE FUNCTION e2() RETURNS void LANGUAGE sql AS ''",
            "SET check_function_bodies = off",
            "CREATE FUNCTION e6() RETURNS int LANGUAGE sql AS ''",
            "RESET check_function_bodies",
        ],
    );
    assert_eq!(one(&mut e, "SELECT e2() IS NULL"), "true");
    let got = one(&mut e, "SELECT e6()");
    assert!(got.starts_with("ERROR"), "{got}");
}
