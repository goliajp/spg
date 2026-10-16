//! 9.2.0 — `(f(x)).*` beside other items or over a FROM, and a function
//! in FROM reading the rows before it, as PostgreSQL 18 answers them.
//!
//! `(f(x)).*` worked only as a statement's lone item with no FROM; the
//! `each` functions joined to a table failed with `relation "s" does not
//! exist`; `ORDER BY 1` over `s.*` from a LATERAL call sorted nothing.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { rows, .. } =
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"))
    else {
        panic!("no rows for {sql}");
    };
    rows.into_iter()
        .map(|r| {
            let cell = |v: &spg_storage::Value| match v {
                v if v.is_null() => String::new(),
                v => spg_engine::eval::value_to_text(v),
            };
            r.values.iter().map(cell).collect::<Vec<_>>().join("|")
        })
        .collect()
}

fn seeded() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE EXTENSION hstore",
        "CREATE TABLE j (id int, d jsonb, x hstore)",
        r#"INSERT INTO j VALUES (1, '{"a":1,"b":"q"}', 'a=>1, b=>2'), (2, '{"c":null}', 'c=>NULL')"#,
        "CREATE FUNCTION kv(n int) RETURNS TABLE(k int, v text) LANGUAGE sql \
         AS 'SELECT n, ''x'' UNION ALL SELECT n+10, ''y'''",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

fn check(cases: &[(&str, &[&str])]) {
    let mut e = seeded();
    for (sql, want) in cases {
        assert_eq!(rows(&mut e, sql), *want, "{sql}");
    }
}

#[test]
fn a_record_expands_beside_other_items_and_over_a_from() {
    check(&[
        (
            "SELECT id, (jsonb_each_text(d)).* FROM j ORDER BY 1, 2",
            &["1|a|1", "1|b|q", "2|c|"],
        ),
        (
            "SELECT id, (jsonb_each(d)).* FROM j ORDER BY 1, 2",
            &["1|a|1", r#"1|b|"q""#, "2|c|null"],
        ),
        (
            "SELECT id, (each(x)).* FROM j ORDER BY 1, 2",
            &["1|a|1", "1|b|2", "2|c|"],
        ),
        (r#"SELECT (jsonb_each_text('{"p":1}')).*"#, &["p|1"]),
        (r#"SELECT 0 AS z, (json_each('{"p":[1]}')).*"#, &["0|p|[1]"]),
        (
            "SELECT pg_typeof(value) FROM (SELECT (jsonb_each(d)).* FROM j) s LIMIT 1",
            &["jsonb"],
        ),
        (
            "SELECT id, (kv(id)).* FROM j ORDER BY 1, 2",
            &["1|1|x", "1|11|y", "2|2|x", "2|12|y"],
        ),
        (
            "SELECT (kv(id)).* FROM j ORDER BY 1",
            &["1|x", "2|x", "11|y", "12|y"],
        ),
        (
            "SELECT id, (jsonb_each(d)).key FROM j ORDER BY 1, 2",
            &["1|a", "1|b", "2|c"],
        ),
    ]);
}

#[test]
fn a_position_orders_the_columns_a_lateral_star_expands_to() {
    check(&[
        (
            "SELECT s.* FROM j, LATERAL kv(j.id) s ORDER BY 1 DESC",
            &["12|y", "11|y", "2|x", "1|x"],
        ),
        (
            "SELECT j.id, s.* FROM j, LATERAL kv(j.id) s ORDER BY 3, 2",
            &["1|1|x", "2|2|x", "1|11|y", "2|12|y"],
        ),
    ]);
}

#[test]
fn an_each_call_joined_in_reads_the_rows_before_it() {
    check(&[
        (
            "SELECT j.id, s.* FROM j, jsonb_each_text(j.d) s ORDER BY 1, 2",
            &["1|a|1", "1|b|q", "2|c|"],
        ),
        (
            "SELECT j.id, s.k, s.v FROM j CROSS JOIN jsonb_each_text(j.d) AS s(k, v) ORDER BY 1, 2",
            &["1|a|1", "1|b|q", "2|c|"],
        ),
        (
            "SELECT j.id, s.* FROM j LEFT JOIN jsonb_each_text(j.d) s ON s.key = 'a' ORDER BY 1, 2",
            &["1|a|1", "2||"],
        ),
        (
            r#"SELECT s.* FROM jsonb_each('{"b":2}') s, jsonb_each_text('{"x":"y"}') t"#,
            &["b|2"],
        ),
    ]);
}
