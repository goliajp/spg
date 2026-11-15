//! An operator inside a subquery over a column of the outer query is
//! resolved before any row, as PostgreSQL 18.6 resolves it: `a.s + 1`
//! with `a.s` the outer text column is `operator does not exist: text +
//! integer` on an empty table. SPG checked a subquery's operators only
//! at run time, after substituting the outer value as an untyped literal,
//! and answered `invalid input syntax for type integer`. Valid correlated
//! subqueries, an inner alias shadowing an outer one included, still run.

use spg_engine::{Engine, QueryResult};

fn run(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

fn rows(e: &mut Engine, sql: &str) -> usize {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => rows.len(),
        other => panic!("{sql}: expected Rows, got {other:?}"),
    }
}

#[test]
fn an_outer_column_types_a_subquery_operator() {
    let mut e = Engine::new();
    run(&mut e, "CREATE TABLE za (id INT, g INT, s TEXT, d date)");
    run(&mut e, "CREATE TABLE zb (id INT, g INT, s TEXT, d date)");
    run(&mut e, "CREATE TABLE zc (id INT, s INT)");
    for sql in [
        "SELECT a.id, (SELECT count(*) FROM zb b WHERE b.g = a.s + 1) FROM za a",
        "SELECT a.id FROM za a WHERE EXISTS (SELECT 1 FROM zb b WHERE b.g = a.s + 1)",
    ] {
        let err = format!("{:?}", e.execute(sql).expect_err(sql));
        assert!(
            err.contains("operator does not exist: text + integer"),
            "{sql}: {err}"
        );
    }
    for sql in [
        "SELECT a.id, (SELECT count(*) FROM zb b WHERE b.s = a.s || 'x') FROM za a",
        "SELECT a.id, (SELECT count(*) FROM zb a WHERE a.s = 'a') FROM za a",
        // the inner `a` shadows the outer one: its `s` is an integer
        "SELECT a.id, (SELECT count(*) FROM zc a WHERE a.s + 1 > 0) FROM za a",
        "SELECT a.id, (SELECT b.d - a.d FROM zb b WHERE b.id = a.id) FROM za a",
        "SELECT a.id FROM za a WHERE a.g IN (SELECT b.g - 0 FROM zb b WHERE b.d >= a.d)",
        "SELECT a.id, (SELECT (SELECT count(*) FROM zb c WHERE c.g = b.g AND c.s = a.s) \
         FROM zb b WHERE b.id = a.id) FROM za a",
    ] {
        assert_eq!(rows(&mut e, sql), 0, "{sql}");
    }
}
