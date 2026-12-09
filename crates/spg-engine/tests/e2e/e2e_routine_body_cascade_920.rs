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

const MADE: &[&str] = &[
    "CREATE TABLE t (v int)",
    "INSERT INTO t VALUES (1), (2)",
    "CREATE FUNCTION k() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM t)",
    "CREATE FUNCTION u1() RETURNS bigint LANGUAGE sql RETURN (SELECT k())",
    "CREATE FUNCTION u2() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT u1() + 1; END",
    "CREATE VIEW uv AS SELECT k() AS n",
    "CREATE TABLE ud (a int, b bigint DEFAULT k())",
];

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
