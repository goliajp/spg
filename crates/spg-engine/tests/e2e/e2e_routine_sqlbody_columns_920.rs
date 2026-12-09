//! 9.2.0 — pg_get_function_sqlbody names every column of a body's queries
//! with its relation, as PostgreSQL 18.6 prints a SQL-standard body even
//! over one relation. Expected values are PostgreSQL 18.6's.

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

/// A query of a SQL-standard body names every column with its relation,
/// over one relation as over several, as pg_get_function_sqlbody prints
/// it.
#[test]
fn a_body_query_names_each_column_with_its_relation() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE TABLE t (v int, w text)",
            "CREATE TABLE t2 (v int)",
            "CREATE FUNCTION f1() RETURNS int LANGUAGE sql RETURN (SELECT max(v) FROM t)",
            "CREATE FUNCTION f2() RETURNS bigint LANGUAGE sql BEGIN ATOMIC \
             SELECT count(*) FROM t WHERE v > 1; SELECT sum(v) FROM t JOIN t2 USING (v); END",
            "CREATE FUNCTION f5() RETURNS SETOF int LANGUAGE sql BEGIN ATOMIC \
             SELECT v FROM t ORDER BY v; END",
            "CREATE FUNCTION f7() RETURNS int LANGUAGE sql BEGIN ATOMIC \
             SELECT x.v FROM t x WHERE x.w = 'a'; END",
            "CREATE FUNCTION f8() RETURNS bigint LANGUAGE sql BEGIN ATOMIC \
             SELECT count(*) FROM (SELECT v FROM t) s WHERE v > 0; END",
        ],
    );
    let mut body = |f: &str| {
        one(
            &mut e,
            &format!("SELECT pg_get_function_sqlbody('{f}'::regproc)"),
        )
    };
    assert_eq!(body("f1"), "RETURN (SELECT max(t.v) AS max FROM t)");
    assert_eq!(
        body("f2"),
        "BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM t\n   WHERE (t.v > 1);\n \
         SELECT sum(t.v) AS sum\n    FROM (t\n      JOIN t2 USING (v));\nEND"
    );
    assert_eq!(
        body("f5"),
        "BEGIN ATOMIC\n SELECT t.v\n    FROM t\n   ORDER BY t.v;\nEND"
    );
    assert_eq!(
        body("f7"),
        "BEGIN ATOMIC\n SELECT x.v\n    FROM t x\n   WHERE (x.w = 'a'::text);\nEND"
    );
    assert_eq!(
        body("f8"),
        "BEGIN ATOMIC\n SELECT count(*) AS count\n    FROM ( SELECT t.v\n            FROM t) s\n   \
         WHERE (s.v > 0);\nEND"
    );
}
