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

/// Every set in a target list runs in lockstep, the shorter padded with
/// NULLs, `(f(x)).*` among them: it expands into one `(f(x)).field` per
/// column rather than a join of the call.
#[test]
fn sets_beside_a_record_expansion_run_in_lockstep() {
    let mut e = seeded();
    for sql in [
        "CREATE TABLE z (id int, d jsonb, x hstore)",
        r#"INSERT INTO z VALUES (1, '{"a":1,"b":2,"c":3}', 'p=>1'), (2, '{"z":9}', 'q=>1, r=>2')"#,
        "CREATE TABLE o (id int, opts text[])",
        "INSERT INTO o VALUES (1, ARRAY['a=1','b=2'])",
    ] {
        e.execute(sql).unwrap();
    }
    let cases: &[(&str, &[&str])] = &[
        (
            "SELECT id, (jsonb_each(d)).*, (each(x)).* FROM z",
            &["1|a|1|p|1", "1|b|2||", "1|c|3||", "2|z|9|q|1", "2|||r|2"],
        ),
        (
            r#"SELECT (jsonb_each_text('{"a":1,"b":2}')).*, (jsonb_each_text('{"x":7}')).*"#,
            &["a|1|x|7", "b|2||"],
        ),
        (
            "SELECT id, (jsonb_each(d)).*, generate_series(1, 2) FROM z",
            &["1|a|1|1", "1|b|2|2", "1|c|3|", "2|z|9|1", "2|||2"],
        ),
        // a built-in table function is a set in a target list too
        (
            "SELECT id, pg_options_to_table(opts) FROM o",
            &["1|(a,1)", "1|(b,2)"],
        ),
        (
            "SELECT id, (pg_options_to_table(opts)).option_name FROM o",
            &["1|a", "1|b"],
        ),
    ];
    for (sql, want) in cases {
        let mut got = rows(&mut e, sql);
        got.sort();
        let mut want = want.to_vec();
        want.sort_unstable();
        assert_eq!(got, want, "{sql}");
    }
}

/// A function's row is a record by its declared type: a set of a composite
/// stays one even with one field, a sort with no FROM names the column a
/// set expanded to rather than running it again, and `.*` of no record
/// type is refused as PG refuses it.
#[test]
fn a_function_row_is_a_record_by_its_declared_type() {
    let mut e = seeded();
    for sql in [
        "CREATE TABLE one (id int)",
        "INSERT INTO one VALUES (1), (2)",
        "CREATE TYPE pair AS (a int, b text)",
        "CREATE FUNCTION pf() RETURNS SETOF pair LANGUAGE sql \
         AS 'SELECT 1, ''x'' UNION ALL SELECT 2, ''y'''",
        "CREATE FUNCTION of() RETURNS SETOF one LANGUAGE sql AS 'SELECT * FROM one'",
        "CREATE FUNCTION tf() RETURNS TABLE(x int) LANGUAGE sql AS 'SELECT 1 UNION ALL SELECT 2'",
        "CREATE TABLE t (id int, name text, score numeric, flag bool)",
        "INSERT INTO t VALUES (1, 'a', 1.5, true)",
    ] {
        e.execute(sql).unwrap();
    }
    let cases: &[(&str, &[&str])] = &[
        ("SELECT 0 AS z, of() ORDER BY 2", &["0|(1)", "0|(2)"]),
        // one column a function names itself is a bare value
        ("SELECT 0 AS z, tf() ORDER BY 2", &["0|1", "0|2"]),
        ("SELECT 0 AS z, pf() ORDER BY 2", &["0|(1,x)", "0|(2,y)"]),
        ("SELECT 0 AS z, (pf()).* ORDER BY 2", &["0|1|x", "0|2|y"]),
        ("SELECT (pf()).*", &["1|x", "2|y"]),
        (
            "SELECT (pg_options_to_table(ARRAY['a=1','b=2'])).*",
            &["a|1", "b|2"],
        ),
        (
            "SELECT (populate_record(NULL::t, 'id=>7, name=>z'::hstore)).*",
            &["7|z||"],
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(rows(&mut e, sql), *want, "{sql}");
    }
    e.execute("CREATE TABLE empty_t (id int)").unwrap();
    for (sql, want) in [
        ("SELECT (upper('x')).*", "type text is not composite"),
        (
            "SELECT (generate_series(1, 2)).*",
            "type integer is not composite",
        ),
        // refused before a row is read, as PG analyses it
        (
            "SELECT (id).* FROM empty_t",
            "type integer is not composite",
        ),
    ] {
        let err = e.execute(sql).unwrap_err().to_string();
        assert!(err.contains(want), "{sql}: {err}");
    }
}
