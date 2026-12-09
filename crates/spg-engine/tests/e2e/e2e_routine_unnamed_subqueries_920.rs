//! 9.2.0 — a routine body's FROM subqueries written without an alias are
//! printed as PostgreSQL 18.6 prints them: `unnamed_subquery`, then
//! `unnamed_subquery_1`, `_2`, … for each next one a query can see, so the
//! printed body, as pg_dump writes it, restores to the same routine.
//! Expected texts and answers are PostgreSQL 18.6's.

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

const TABLES: &[&str] = &[
    "CREATE TABLE t (v int, w text)",
    "INSERT INTO t VALUES (1, 'a'), (2, 'b')",
];

/// Each routine's body, how PostgreSQL prints it under the default path
/// (`None` where SPG prints it otherwise), and what calling it answers.
const ROUTINES: &[(&str, &str, Option<&str>, &str)] = &[
    (
        "b1",
        "SELECT count(*) FROM (SELECT v FROM t), (SELECT w FROM t)",
        Some(
            "BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM ( SELECT t.v\n            \
             FROM t) unnamed_subquery,\n     ( SELECT t.w\n            \
             FROM t) unnamed_subquery_1;\nEND",
        ),
        "4",
    ),
    (
        "b2",
        "SELECT count(*) FROM (SELECT v FROM (SELECT v FROM t))",
        Some(
            "BEGIN ATOMIC\n SELECT count(*) AS count\n    \
             FROM ( SELECT unnamed_subquery_1.v\n            \
             FROM ( SELECT t.v\n                    FROM t) unnamed_subquery_1) \
             unnamed_subquery;\nEND",
        ),
        "2",
    ),
    (
        "b3",
        "SELECT count(*) FROM (SELECT v FROM t) AS unnamed_subquery, (SELECT w FROM t)",
        Some(
            "BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM ( SELECT t.v\n            \
             FROM t) unnamed_subquery,\n     ( SELECT t.w\n            \
             FROM t) unnamed_subquery_1;\nEND",
        ),
        "4",
    ),
    // PostgreSQL numbers the items in FROM order and renames the user's
    // `unnamed_subquery` to `unnamed_subquery_1`; SPG keeps the user's
    (
        "b4",
        "SELECT count(*) FROM (SELECT w FROM t), (SELECT v FROM t) AS unnamed_subquery",
        None,
        "4",
    ),
    (
        "b5",
        "SELECT count(*) FROM (SELECT v FROM t) JOIN (SELECT w FROM t) ON true WHERE v > 0",
        Some(
            "BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM (( SELECT t.v\n            \
             FROM t) unnamed_subquery\n      JOIN ( SELECT t.w\n            \
             FROM t) unnamed_subquery_1 ON (true))\n   \
             WHERE (unnamed_subquery.v > 0);\nEND",
        ),
        "4",
    ),
    (
        "b6",
        "SELECT count(*) FROM (SELECT v FROM t), \
         (SELECT v AS x FROM (SELECT v FROM t), (SELECT w FROM t))",
        Some(
            "BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM ( SELECT t.v\n            \
             FROM t) unnamed_subquery,\n     ( SELECT unnamed_subquery_2.v AS x\n            \
             FROM ( SELECT t.v\n                    FROM t) unnamed_subquery_2,\n             \
             ( SELECT t.w\n                    FROM t) unnamed_subquery_3) \
             unnamed_subquery_1;\nEND",
        ),
        "8",
    ),
    (
        "b7",
        "SELECT count(*) FROM (SELECT v FROM t) WHERE v IN (SELECT v FROM (SELECT v FROM t))",
        Some(
            "BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM ( SELECT t.v\n            \
             FROM t) unnamed_subquery\n   \
             WHERE (unnamed_subquery.v IN ( SELECT unnamed_subquery_1.v\n            \
             FROM ( SELECT t.v\n                    FROM t) unnamed_subquery_1));\nEND",
        ),
        "2",
    ),
    (
        "b9",
        "SELECT count(*) FROM (SELECT v FROM t) AS unnamed_subquery_1, (SELECT w FROM t), \
         (SELECT v AS x FROM t)",
        Some(
            "BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM ( SELECT t.v\n            \
             FROM t) unnamed_subquery_1,\n     ( SELECT t.w\n            \
             FROM t) unnamed_subquery,\n     ( SELECT t.v AS x\n            \
             FROM t) unnamed_subquery_2;\nEND",
        ),
        "8",
    ),
    (
        "b10",
        "SELECT count(*) FROM t AS unnamed_subquery, (SELECT w FROM t)",
        Some(
            "BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM t unnamed_subquery,\n     \
             ( SELECT t.w\n            FROM t) unnamed_subquery_1;\nEND",
        ),
        "4",
    ),
    // each arm of a set operation names its own from the start; SPG lays
    // the second arm out otherwise
    (
        "b11",
        "SELECT count(*) FROM (SELECT v FROM t) UNION ALL SELECT count(*) FROM (SELECT w FROM t)",
        None,
        "2",
    ),
    // a WITH query is named after the query around it, `unnamed_subquery_1`
    // here; SPG does not lay a WITH query out
    (
        "b12",
        "WITH c AS (SELECT v FROM (SELECT v FROM t)) SELECT count(*) FROM c, (SELECT w FROM t)",
        None,
        "4",
    ),
    (
        "b14",
        "SELECT count(*) FROM (SELECT v FROM t) x, (SELECT w FROM t), (SELECT v AS y FROM t)",
        Some(
            "BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM ( SELECT t.v\n            \
             FROM t) x,\n     ( SELECT t.w\n            FROM t) unnamed_subquery,\n     \
             ( SELECT t.v AS y\n            FROM t) unnamed_subquery_1;\nEND",
        ),
        "8",
    ),
    (
        "b15",
        "SELECT max(w) FROM (SELECT v FROM t), (SELECT w FROM t) WHERE v > 0",
        Some(
            "BEGIN ATOMIC\n SELECT max(unnamed_subquery_1.w) AS max\n    \
             FROM ( SELECT t.v\n            \
             FROM t) unnamed_subquery,\n     ( SELECT t.w\n            \
             FROM t) unnamed_subquery_1\n   WHERE (unnamed_subquery.v > 0);\nEND",
        ),
        "b",
    ),
];

/// Every statement of a body names its own from the start.
const TWO_STATEMENTS: &str = "CREATE FUNCTION b13() RETURNS bigint LANGUAGE sql BEGIN ATOMIC \
     SELECT count(*) FROM (SELECT v FROM t); \
     SELECT count(*) FROM (SELECT w FROM t), (SELECT v FROM t); END";

const B13: &str = "BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM ( SELECT t.v\n            \
     FROM t) unnamed_subquery;\n SELECT count(*) AS count\n    FROM ( SELECT t.w\n            \
     FROM t) unnamed_subquery,\n     ( SELECT t.v\n            FROM t) unnamed_subquery_1;\nEND";

const RETURN_FORM: &str = "CREATE FUNCTION b8() RETURNS int LANGUAGE sql \
     RETURN (SELECT max(v) FROM (SELECT v FROM t), (SELECT w FROM t))";

const B8: &str = "RETURN (SELECT max(unnamed_subquery.v) AS max FROM (SELECT t.v FROM t) \
     unnamed_subquery, (SELECT t.w FROM t) unnamed_subquery_1)";

fn made() -> Engine {
    let mut e = Engine::new();
    run(&mut e, TABLES);
    for (f, body, _, _) in ROUTINES {
        let ret = if *f == "b15" { "text" } else { "bigint" };
        run(
            &mut e,
            &[&format!(
                "CREATE FUNCTION {f}() RETURNS {ret} LANGUAGE sql BEGIN ATOMIC {body}; END"
            )],
        );
    }
    run(&mut e, &[TWO_STATEMENTS, RETURN_FORM]);
    e
}

fn body(e: &mut Engine, f: &str) -> String {
    one(
        e,
        &format!("SELECT pg_catalog.pg_get_function_sqlbody('public.{f}'::regproc)"),
    )
}

fn names() -> impl Iterator<Item = &'static str> {
    ROUTINES.iter().map(|r| r.0).chain(["b13", "b8"])
}

/// Each body prints with a name of its own for every unnamed subquery, as
/// PostgreSQL prints it.
#[test]
fn unnamed_subqueries_print_with_names_of_their_own() {
    let mut e = made();
    for (f, _, printed, answer) in ROUTINES {
        if let Some(printed) = printed {
            assert_eq!(body(&mut e, f), *printed, "{f} as printed");
        }
        assert_eq!(
            one(&mut e, &format!("SELECT {f}()")),
            *answer,
            "{f} answers"
        );
    }
    assert_eq!(body(&mut e, "b13"), B13, "b13 as printed");
    assert_eq!(body(&mut e, "b8"), B8, "b8 as printed");
    assert_eq!(one(&mut e, "SELECT b8()"), "2", "b8 answers");
}

/// Printed as pg_dump prints it, under an empty path, and run under that
/// path in a fresh database, each body makes the routine printed and
/// answering the same.
#[test]
fn unnamed_subqueries_restore_from_a_dump() {
    let mut e = made();
    let mut restored = Engine::new();
    run(&mut restored, TABLES);
    for f in names() {
        run(&mut e, &["SET search_path = ''"]);
        let def = one(
            &mut e,
            &format!("SELECT pg_catalog.pg_get_functiondef('public.{f}'::regproc)"),
        );
        run(&mut e, &["RESET search_path"]);
        run(
            &mut restored,
            &["SET search_path = ''", &def, "RESET search_path"],
        );
        assert_eq!(body(&mut restored, f), body(&mut e, f), "{f} restored");
        let call = format!("SELECT {f}()");
        assert_eq!(
            one(&mut restored, &call),
            one(&mut e, &call),
            "{f} restored answers"
        );
    }
}
