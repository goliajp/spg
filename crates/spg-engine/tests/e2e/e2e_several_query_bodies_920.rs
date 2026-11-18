//! A `LANGUAGE sql` body of several queries runs each in turn and answers
//! with the last, an error naming the statement it came from; a
//! `set_config` value may be a query's answer; and a PL/pgSQL statement
//! reads the body's variables inside its subqueries too. Every expected
//! value is PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

fn err(e: &mut Engine, sql: &str) -> String {
    e.execute(sql).map(|_| ()).unwrap_err().to_string()
}

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in ["create table mt (a int)", "insert into mt values (1), (2)"] {
        e.execute(sql).unwrap();
    }
    e
}

#[test]
fn a_body_of_several_queries_answers_with_the_last() {
    let mut e = engine();
    for sql in [
        "create function f2() returns int language sql as 'select 1; select 2'",
        "create function f8() returns int language sql as 'select 1/0; select 2'",
        "create function f9(x int) returns text language sql as \
         'select set_config(''my.v'', x::text, false); select current_setting(''my.v'')'",
        "create function f10() returns setof int language sql as \
         'select 1; select generate_series(1, 3)'",
        "create function g1(x int) returns int language sql as \
         'select a from mt where a = x; select 10 / x'",
        "create function g5(x int) returns setof int language sql as \
         'select 1; select 10 / x from (values (1)) v(y)'",
    ] {
        e.execute(sql).unwrap();
    }
    assert_eq!(rows(&mut e, "select f2(), f9(4), g1(2)"), ["2|4|5"]);
    assert_eq!(rows(&mut e, "select * from f10()"), ["1", "2", "3"]);
    // the scalar call reads the set as PostgreSQL does, in a subquery too
    assert_eq!(rows(&mut e, "select (select count(*) from f10())"), ["3"]);
    for (sql, statement) in [
        ("select f8()", "\"f8\" statement 1"),
        ("select g1(0)", "\"g1\" statement 2"),
        ("select * from g5(0)", "\"g5\" statement 2"),
    ] {
        let got = err(&mut e, sql);
        assert!(got.contains("division by zero"), "{sql}: {got}");
        assert!(
            got.contains(&format!("SQL function {statement}")),
            "{sql}: {got}"
        );
    }
}

#[test]
fn a_query_answers_a_set_config_and_a_variable_reaches_a_subquery() {
    let mut e = engine();
    for sql in [
        "select set_config('my.h', (select count(*) from mt)::text, false)",
        "do $$ begin perform set_config('my.k', (select count(*) from mt)::text, false); end $$",
        "create function h3(x int) returns text language plpgsql as $$ begin \
         perform set_config('my.a', (select count(*) from mt where a > x)::text, false); \
         return current_setting('my.a'); end $$",
        "create function h5(x int) returns int language plpgsql as $$ declare n int; begin \
         select (select count(*) from mt where a > x) into n; return n; end $$",
        "create function k2(x int) returns bool language plpgsql as $$ declare r bool; begin \
         select exists (select 1 from mt where a = x) into r; return r; end $$",
        "create function g2(x int) returns int language sql as \
         'select set_config(''my.g'', (select count(*) from mt where a > x)::text, false); \
         select current_setting(''my.g'')::int'",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        rows(
            &mut e,
            "select current_setting('my.h'), current_setting('my.k'), h3(0), h5(0), \
             k2(2), k2(9), g2(0), g2(1)"
        ),
        ["2|2|2|2|true|false|2|1"]
    );
}
