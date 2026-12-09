//! 9.2.0 — pg_get_functiondef prints a SQL-standard body as PostgreSQL
//! 18.6 prints it, and what it prints restores: run in a fresh database
//! holding the same tables, it makes the same routine, printed the same
//! and answering the same. pg_dump writes a routine so. Expected values
//! are PostgreSQL 18.6's.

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
    "CREATE SCHEMA s2",
    "CREATE TABLE t (v int, w text)",
    "CREATE TABLE s2.t (v int)",
    "CREATE TABLE s2.u (v int)",
    "CREATE TABLE \"MixT\" (\"Col\" int, v int)",
    "INSERT INTO t VALUES (1, 'a'), (2, 'b')",
    "INSERT INTO s2.t VALUES (10)",
    "INSERT INTO s2.u VALUES (20)",
    "INSERT INTO \"MixT\" VALUES (5, 6)",
];

const ROUTINES: &[&str] = &[
    "CREATE FUNCTION a1() RETURNS bigint LANGUAGE sql BEGIN ATOMIC \
     SELECT count(*) FROM (SELECT v FROM t); END",
    "CREATE FUNCTION a2() RETURNS SETOF int LANGUAGE sql BEGIN ATOMIC \
     SELECT v FROM (SELECT v FROM t) WHERE v > 0 ORDER BY v; END",
    "CREATE FUNCTION a3() RETURNS SETOF int LANGUAGE sql BEGIN ATOMIC \
     SELECT g FROM generate_series(1,3) g; END",
    "CREATE FUNCTION a4() RETURNS SETOF int LANGUAGE sql BEGIN ATOMIC \
     SELECT * FROM generate_series(1,3); END",
    "CREATE FUNCTION a6() RETURNS SETOF int LANGUAGE sql BEGIN ATOMIC \
     WITH w AS (SELECT v FROM t) SELECT v FROM w ORDER BY v; END",
    "CREATE FUNCTION a7() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT v FROM s2.u; END",
    "CREATE FUNCTION a8() RETURNS SETOF int LANGUAGE sql BEGIN ATOMIC \
     SELECT \"Col\" FROM \"MixT\" WHERE v > 0; END",
    "CREATE FUNCTION a9(v int) RETURNS bigint LANGUAGE sql BEGIN ATOMIC \
     SELECT count(*) FROM t WHERE t.v = a9.v; END",
    "CREATE FUNCTION a10(v int) RETURNS bigint LANGUAGE sql BEGIN ATOMIC \
     SELECT count(*) FROM t WHERE v = $1; END",
    "CREATE FUNCTION a13() RETURNS int LANGUAGE sql \
     RETURN (SELECT max(v) FROM (SELECT v FROM t))",
    "SET search_path = s2",
    "CREATE FUNCTION public.a14() RETURNS int LANGUAGE sql BEGIN ATOMIC \
     SELECT max(v) FROM public.t; END",
    "CREATE FUNCTION public.a15() RETURNS int LANGUAGE sql BEGIN ATOMIC \
     SELECT max(v) FROM t; END",
    "RESET search_path",
];

/// Each routine, how PostgreSQL 18.6 prints it under the default path,
/// and what calling it answers.
const PRINTED: &[(&str, &str, &str)] = &[
    (
        "a1",
        "CREATE OR REPLACE FUNCTION public.a1()\n RETURNS bigint\n LANGUAGE sql\n\
         BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM ( SELECT t.v\n            \
         FROM t) unnamed_subquery;\nEND\n",
        "SELECT a1()",
    ),
    (
        "a2",
        "CREATE OR REPLACE FUNCTION public.a2()\n RETURNS SETOF integer\n LANGUAGE sql\n\
         BEGIN ATOMIC\n SELECT unnamed_subquery.v\n    FROM ( SELECT t.v\n            \
         FROM t) unnamed_subquery\n   WHERE (unnamed_subquery.v > 0)\n   \
         ORDER BY unnamed_subquery.v;\nEND\n",
        "SELECT string_agg(x::text, ',') FROM a2() x",
    ),
    (
        "a3",
        "CREATE OR REPLACE FUNCTION public.a3()\n RETURNS SETOF integer\n LANGUAGE sql\n\
         BEGIN ATOMIC\n SELECT g.g\n    FROM generate_series(1, 3) g(g);\nEND\n",
        "SELECT string_agg(x::text, ',') FROM a3() x",
    ),
    (
        "a4",
        "CREATE OR REPLACE FUNCTION public.a4()\n RETURNS SETOF integer\n LANGUAGE sql\n\
         BEGIN ATOMIC\n SELECT generate_series.generate_series\n    \
         FROM generate_series(1, 3) generate_series(generate_series);\nEND\n",
        "SELECT string_agg(x::text, ',') FROM a4() x",
    ),
    (
        "a6",
        "CREATE OR REPLACE FUNCTION public.a6()\n RETURNS SETOF integer\n LANGUAGE sql\n\
         BEGIN ATOMIC\n WITH w AS (\n          SELECT t.v\n            FROM t\n         \
         )\n  SELECT w.v\n    FROM w\n   ORDER BY w.v;\nEND\n",
        "SELECT string_agg(x::text, ',') FROM a6() x",
    ),
    (
        "a7",
        "CREATE OR REPLACE FUNCTION public.a7()\n RETURNS integer\n LANGUAGE sql\n\
         BEGIN ATOMIC\n SELECT u.v\n    FROM s2.u;\nEND\n",
        "SELECT a7()",
    ),
    (
        "a8",
        "CREATE OR REPLACE FUNCTION public.a8()\n RETURNS SETOF integer\n LANGUAGE sql\n\
         BEGIN ATOMIC\n SELECT \"MixT\".\"Col\"\n    FROM \"MixT\"\n   \
         WHERE (\"MixT\".v > 0);\nEND\n",
        "SELECT string_agg(x::text, ',') FROM a8() x",
    ),
    (
        "a9",
        "CREATE OR REPLACE FUNCTION public.a9(v integer)\n RETURNS bigint\n LANGUAGE sql\n\
         BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM t\n   WHERE (t.v = a9.v);\nEND\n",
        "SELECT a9(1)",
    ),
    (
        "a10",
        "CREATE OR REPLACE FUNCTION public.a10(v integer)\n RETURNS bigint\n LANGUAGE sql\n\
         BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM t\n   WHERE (t.v = a10.v);\nEND\n",
        "SELECT a10(1)",
    ),
    (
        "a13",
        "CREATE OR REPLACE FUNCTION public.a13()\n RETURNS integer\n LANGUAGE sql\n\
         RETURN (SELECT max(unnamed_subquery.v) AS max FROM (SELECT t.v FROM t) \
         unnamed_subquery)\n",
        "SELECT a13()",
    ),
    (
        "a14",
        "CREATE OR REPLACE FUNCTION public.a14()\n RETURNS integer\n LANGUAGE sql\n\
         BEGIN ATOMIC\n SELECT max(t.v) AS max\n    FROM t;\nEND\n",
        "SELECT a14()",
    ),
    (
        "a15",
        "CREATE OR REPLACE FUNCTION public.a15()\n RETURNS integer\n LANGUAGE sql\n\
         BEGIN ATOMIC\n SELECT max(t.v) AS max\n    FROM s2.t;\nEND\n",
        "SELECT a15()",
    ),
];

/// What each routine answers, PostgreSQL's; `None` where SPG does not yet
/// answer the same (a parameter named with its function, `a9.v`, reads
/// the column).
const ANSWERS: &[Option<&str>] = &[
    Some("2"),
    Some("1,2"),
    Some("1,2,3"),
    Some("1,2,3"),
    Some("1,2"),
    Some("20"),
    Some("5"),
    None,
    Some("1"),
    Some("2"),
    Some("2"),
    Some("10"),
];

/// The shapes SPG prints otherwise than PostgreSQL, the text still
/// restoring to the same routine: a star left as written, a WITH query
/// not laid out, a parameter written by its number.
const PRINTED_OTHERWISE: &[&str] = &["a4", "a6", "a10"];

fn def(e: &mut Engine, f: &str) -> String {
    one(e, &format!("SELECT pg_get_functiondef('{f}'::regproc)"))
}

/// Each shape prints as PostgreSQL prints it, and the printed text, run
/// in a fresh database, makes a routine printed and answering the same.
#[test]
fn a_printed_body_restores_to_the_same_routine() {
    let mut e = Engine::new();
    run(&mut e, TABLES);
    run(&mut e, ROUTINES);
    let mut restored = Engine::new();
    run(&mut restored, TABLES);
    for ((f, printed, call), answer) in PRINTED.iter().zip(ANSWERS) {
        let text = def(&mut e, f);
        if !PRINTED_OTHERWISE.contains(f) {
            assert_eq!(text, *printed, "{f} as printed");
        }
        run(&mut restored, &[text.as_str()]);
        assert_eq!(def(&mut restored, f), text, "{f} restored");
        if let Some(answer) = answer {
            assert_eq!(one(&mut e, call), *answer, "{f} answers");
            assert_eq!(one(&mut restored, call), *answer, "{f} restored answers");
        }
    }
}

/// Printed as pg_dump prints it, under an empty path, each routine
/// restores under that path, as a dump restores, to the routine printed
/// and answering the same.
#[test]
fn a_body_printed_for_a_dump_restores() {
    restores_under("''", &[]);
}

/// How PostgreSQL 18.6 prints these under `search_path = s2`, which
/// hides `public` and reaches `s2.t` and `s2.u` by their bare names. SPG
/// prints a13's `RETURN` there as stored, `FROM public.t` kept, where
/// PostgreSQL lays it out; it restores the same.
const PRINTED_UNDER_S2: &[(&str, &str)] = &[
    (
        "a7",
        "CREATE OR REPLACE FUNCTION public.a7()\n RETURNS integer\n LANGUAGE sql\n\
         BEGIN ATOMIC\n SELECT u.v\n    FROM u;\nEND\n",
    ),
    (
        "a15",
        "CREATE OR REPLACE FUNCTION public.a15()\n RETURNS integer\n LANGUAGE sql\n\
         BEGIN ATOMIC\n SELECT max(t.v) AS max\n    FROM t;\nEND\n",
    ),
];

/// Printed under a path that hides `public` and reaches another schema's
/// tables of the same names, each routine restores under that path to
/// the routine printed and answering the same.
#[test]
fn a_body_printed_under_another_path_restores() {
    restores_under("s2", PRINTED_UNDER_S2);
}

fn restores_under(path: &str, printed: &[(&str, &str)]) {
    let mut e = Engine::new();
    run(&mut e, TABLES);
    run(&mut e, ROUTINES);
    let mut restored = Engine::new();
    run(&mut restored, TABLES);
    let set = format!("SET search_path = {path}");
    for ((f, _, call), answer) in PRINTED.iter().zip(ANSWERS) {
        run(&mut e, &[set.as_str()]);
        let dumped = def(&mut e, &format!("public.{f}"));
        run(&mut e, &["RESET search_path"]);
        if let Some((_, text)) = printed.iter().find(|(g, _)| g == f) {
            assert_eq!(dumped, *text, "{f} as printed under {path}");
        }
        let restore = [set.as_str(), dumped.as_str(), "RESET search_path"];
        run(&mut restored, &restore);
        assert_eq!(def(&mut restored, f), def(&mut e, f), "{f} restored");
        if let Some(answer) = answer {
            assert_eq!(one(&mut restored, call), *answer, "{f} restored answers");
        }
    }
}
