//! 9.2.0 — what depends on a SQL-standard routine goes with it: a routine
//! calling it, a view, a column default, an aggregate folding through it,
//! whether DROP … CASCADE or the end of the session whose temporary table
//! the routine reads takes it. A routine bound to one session's temporary
//! table is refused to every other session. Expected values are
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
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            // the server peels SPG's layer prefixes off what it sends
            let mut msg = msg.as_str();
            while let Some(l) = ["unsupported: ", "eval: "]
                .into_iter()
                .find(|l| msg.starts_with(l))
            {
                msg = &msg[l.len()..];
            }
            format!("ERROR {code} {msg}")
        }
    }
}

fn run(e: &mut Engine, sqls: &[&str]) {
    for sql in sqls {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
}

const OTHERS: &str = "ERROR 0A000 cannot access temporary tables of other sessions";

/// While the session that made a temporary table is still open, another
/// session's call of a routine bound to it reads and writes nothing of it.
#[test]
fn another_session_cannot_reach_a_temporary_table_through_a_routine() {
    let mut e = Engine::new();
    e.set_current_session(916_101);
    run(
        &mut e,
        &[
            "CREATE TEMP TABLE tt (v int)",
            "INSERT INTO tt VALUES (1), (2)",
            "CREATE FUNCTION tf() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM tt)",
            "CREATE FUNCTION ti() RETURNS void LANGUAGE sql \
             BEGIN ATOMIC INSERT INTO tt VALUES (9); END",
            "CREATE FUNCTION ts() RETURNS SETOF int LANGUAGE sql \
             BEGIN ATOMIC SELECT v FROM tt; END",
            "CREATE PROCEDURE tp() LANGUAGE sql BEGIN ATOMIC INSERT INTO tt VALUES (8); END",
        ],
    );
    assert_eq!(one(&mut e, "SELECT tf()"), "2");
    e.set_current_session(916_102);
    for sql in [
        "SELECT tf()",
        "SELECT ti()",
        "SELECT * FROM ts()",
        "CALL tp()",
    ] {
        let got = one(&mut e, sql);
        assert!(got.starts_with(OTHERS), "{sql}: {got}");
    }
    // a temporary table of its own of that name is not the one bound
    run(&mut e, &["CREATE TEMP TABLE tt (v int)"]);
    let got = one(&mut e, "SELECT tf()");
    assert!(got.starts_with(OTHERS), "{got}");
    assert_eq!(one(&mut e, "SELECT count(*) FROM tt"), "0");
    e.set_current_session(916_101);
    assert_eq!(one(&mut e, "SELECT tf()"), "2");
    assert_eq!(one(&mut e, "SELECT count(*) FROM tt"), "2");
}

/// The end of a session takes the routines reading its temporary table
/// and, as CASCADE would, the routines calling them, the views over them,
/// the aggregates folding through them and the column defaults calling
/// them; the table holding such a default stays.
#[test]
fn the_end_of_a_session_takes_what_depends_on_its_routines() {
    let mut e = Engine::new();
    e.set_current_session(916_201);
    run(
        &mut e,
        &[
            "CREATE TEMP TABLE tt (v int)",
            "INSERT INTO tt VALUES (1), (2)",
            "CREATE FUNCTION tf() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM tt)",
            "CREATE FUNCTION tk() RETURNS int LANGUAGE sql RETURN 1",
            "CREATE FUNCTION tu() RETURNS bigint LANGUAGE sql RETURN (SELECT tf() + 1)",
            "CREATE FUNCTION tw() RETURNS bigint LANGUAGE sql RETURN (SELECT tu() + 1)",
            "CREATE VIEW tv AS SELECT tf() AS n",
            "CREATE TABLE td (a int, b bigint DEFAULT tf())",
            "CREATE FUNCTION sf(bigint, int) RETURNS bigint LANGUAGE sql \
             RETURN $1 + $2 + (SELECT count(*) FROM tt)",
            "CREATE AGGREGATE ag(int) (sfunc = sf, stype = bigint, initcond = '0')",
        ],
    );
    assert_eq!(one(&mut e, "SELECT tw()"), "4");
    e.end_session(916_201);
    e.set_current_session(916_202);
    assert_eq!(
        one(
            &mut e,
            "SELECT string_agg(proname, ',' ORDER BY proname) FROM pg_proc \
             WHERE proname IN ('tf', 'tk', 'tu', 'tw', 'sf', 'ag')"
        ),
        "tk"
    );
    assert_eq!(
        one(
            &mut e,
            "SELECT string_agg(relname, ',' ORDER BY relname) FROM pg_class \
             WHERE relname IN ('tv', 'td')"
        ),
        "td"
    );
    assert_eq!(
        one(
            &mut e,
            "SELECT column_default IS NULL FROM information_schema.columns \
             WHERE table_name = 'td' AND column_name = 'b'"
        ),
        "true"
    );
}

const MADE: &[&str] = &[
    "CREATE TABLE t (v int)",
    "INSERT INTO t VALUES (1), (2)",
    "CREATE FUNCTION k() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM t)",
    "CREATE FUNCTION u1() RETURNS bigint LANGUAGE sql RETURN (SELECT k())",
    "CREATE FUNCTION u2() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT u1() + 1; END",
    "CREATE VIEW uv AS SELECT k() AS n",
    "CREATE TABLE ud (a int, b bigint DEFAULT k())",
];

/// A routine calling a routine that goes is a dependent of it, listed
/// with what depends on it in turn, and goes with it under CASCADE.
#[test]
fn a_routine_calling_one_that_goes_is_its_dependent() {
    let mut e = Engine::new();
    run(&mut e, MADE);
    assert_eq!(
        one(&mut e, "DROP FUNCTION u1()"),
        "ERROR 2BP01 cannot drop function u1() because other objects depend on it\n\
         DETAIL:  function u2() depends on function u1()\n\
         HINT:  Use DROP ... CASCADE to drop the dependent objects too."
    );
    assert_eq!(
        one(&mut e, "DROP TABLE t"),
        "ERROR 2BP01 cannot drop table t because other objects depend on it\n\
         DETAIL:  function k() depends on table t\n\
         function u1() depends on function k()\n\
         function u2() depends on function u1()\n\
         view uv depends on function k()\n\
         default value for column b of table ud depends on function k()\n\
         HINT:  Use DROP ... CASCADE to drop the dependent objects too."
    );
    let _ = e.take_notices();
    run(&mut e, &["DROP TABLE t CASCADE"]);
    let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
    assert_eq!(
        notices,
        ["drop cascades to 5 other objects\n\
          DETAIL:  drop cascades to function k()\n\
          drop cascades to function u1()\n\
          drop cascades to function u2()\n\
          drop cascades to view uv\n\
          drop cascades to default value for column b of table ud"]
    );
    assert_eq!(
        one(
            &mut e,
            "SELECT count(*) FROM pg_proc WHERE proname IN ('k', 'u1', 'u2')"
        ),
        "0"
    );
    run(
        &mut e,
        &[
            "CREATE FUNCTION k() RETURNS bigint LANGUAGE sql RETURN 7",
            "CREATE FUNCTION u1() RETURNS bigint LANGUAGE sql RETURN (SELECT k())",
            "DROP FUNCTION k() CASCADE",
        ],
    );
    assert_eq!(
        one(
            &mut e,
            "SELECT count(*) FROM pg_proc WHERE proname IN ('k', 'u1')"
        ),
        "0"
    );
}

/// Under the empty search path pg_dump sets, a RETURN body keeps the name
/// of its subquery's output column as well as the schema of its table.
#[test]
fn a_return_body_under_an_empty_path_keeps_its_output_name() {
    let mut e = Engine::new();
    run(&mut e, &MADE[..3]);
    run(&mut e, &["SET search_path = ''"]);
    assert_eq!(
        one(
            &mut e,
            "SELECT pg_get_function_sqlbody('public.k'::regproc)"
        ),
        "RETURN (SELECT count(*) AS count FROM public.t)"
    );
    run(&mut e, &["RESET search_path"]);
    assert_eq!(
        one(&mut e, "SELECT pg_get_function_sqlbody('k'::regproc)"),
        "RETURN (SELECT count(*) AS count FROM t)"
    );
}

/// An empty body of a function declared to return a value, let in with
/// check_function_bodies off, is refused when called.
#[test]
fn an_empty_body_that_must_return_a_value_is_refused() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "SET check_function_bodies = off",
            "CREATE FUNCTION e6() RETURNS int LANGUAGE sql AS ''",
            "RESET check_function_bodies",
        ],
    );
    let got = one(&mut e, "SELECT e6()");
    assert!(
        got.starts_with(
            "ERROR 42P13 return type mismatch in function declared to return integer\n\
             DETAIL:  Function's final statement must be SELECT or INSERT/UPDATE/DELETE/MERGE \
             RETURNING."
        ),
        "{got}"
    );
}

/// The routines reading a table are listed the first made first.
#[test]
fn the_routines_reading_a_table_are_listed_as_made() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE TABLE t (v int)",
            "CREATE FUNCTION a() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM t)",
            "CREATE FUNCTION k() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM t)",
        ],
    );
    assert_eq!(
        one(&mut e, "DROP TABLE t"),
        "ERROR 2BP01 cannot drop table t because other objects depend on it\n\
         DETAIL:  function a() depends on table t\n\
         function k() depends on table t\n\
         HINT:  Use DROP ... CASCADE to drop the dependent objects too."
    );
}
