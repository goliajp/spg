//! 9.2.0 — a whole row is a record of the row type of the FROM item it
//! comes from, never of a type its name happens to name: a VALUES list, a
//! derived table, a view, a CTE under the type's name or a UNION of them
//! gives no record of the type `a`, so a value it holds that does not fit
//! `a` is fitted or refused, never stored as it is.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    let QueryResult::Rows { rows, .. } =
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"))
    else {
        panic!("{sql}: expected rows");
    };
    rows.iter()
        .map(|r| {
            r.values
                .iter()
                .map(spg_engine::eval::value_to_text)
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
}

fn refused(e: &mut Engine, sql: &str, says: &str) {
    let err = e.execute(sql).map(|_| ()).unwrap_err().to_string();
    assert!(err.contains(says), "{sql}: {err}");
}

const STORED: &str = "(\"2020-01-01 00:00:00.123456\",{abcdef},abc)";

/// Values none of which fits `a`'s fields.
const LONG: &str =
    "('2020-01-01 00:00:00.123456'::timestamp, '{abcdef}'::varchar[], 'abcdef'::varchar)";

/// A record of `a` in `b` as an older release stored it without fitting
/// it, which the view `vw` answers as a row of its own, and a row of `a`.
fn older() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE a (ts timestamp(2), v varchar(3)[], w varchar(3))",
        "CREATE TABLE b (k int, r a)",
        "CREATE TABLE bc (k int, r b)",
        "CREATE VIEW vw AS SELECT (r).ts, (r).v, (r).w FROM b",
        "INSERT INTO a VALUES ('2020-01-01 00:00:00.1', ARRAY['ab'], 'ab')",
    ] {
        ok(&mut e, sql);
    }
    e.replay_as_older_release(true);
    ok(
        &mut e,
        "INSERT INTO b VALUES (1, ROW('2020-01-01 00:00:00.123456', ARRAY['abcdef'], 'abc'))",
    );
    e.replay_as_older_release(false);
    e
}

fn count(e: &mut Engine) -> String {
    one(e, "SELECT count(*) FROM b")
}

#[test]
fn a_values_list_or_derived_tables_row_named_like_the_type_is_refused() {
    let mut e = older();
    let says = "cannot cast type record to a";
    let values = format!("(VALUES {LONG}) a(ts, v, w)");
    refused(
        &mut e,
        &format!("INSERT INTO b SELECT 2, a FROM {values}"),
        says,
    );
    let unaliased = "(SELECT '2020-01-01 00:00:00.123456'::timestamp, '{abcdef}'::varchar[], \
                     'abcdef'::varchar) a";
    refused(
        &mut e,
        &format!("INSERT INTO b SELECT 3, a FROM {unaliased}"),
        says,
    );
    refused(
        &mut e,
        &format!("INSERT INTO b SELECT 4, a FROM {values} UNION ALL SELECT 5, a FROM {values}"),
        says,
    );
    // a column a derived table passes on holds the record it was given
    refused(
        &mut e,
        &format!("INSERT INTO b SELECT 6, s.x FROM (SELECT a AS x FROM {values}) s"),
        says,
    );
    assert_eq!(count(&mut e), "1");
}

#[test]
fn a_record_a_derived_table_passes_on_is_fitted_by_a_cast() {
    let mut e = older();
    let values = format!("(VALUES {LONG}) a(ts, v, w)");
    ok(
        &mut e,
        &format!("INSERT INTO b SELECT 6, s.x::a FROM (SELECT a AS x FROM {values}) s"),
    );
    assert_eq!(
        one(&mut e, "SELECT r FROM b WHERE k = 6"),
        "(\"2020-01-01 00:00:00.12\",{abc},abc)"
    );
}

#[test]
fn a_views_row_is_fitted_to_the_type() {
    let mut e = older();
    let says = "value too long for type character varying(3)";
    refused(&mut e, "INSERT INTO b SELECT 7, a FROM vw a", says);
    refused(&mut e, "INSERT INTO b SELECT 7, vw FROM vw", says);
    assert_eq!(count(&mut e), "1");
}

#[test]
fn a_union_of_a_tables_rows_and_rows_of_no_type_is_refused() {
    let mut e = older();
    let values = format!("(VALUES {LONG}) a(ts, v, w)");
    refused(
        &mut e,
        &format!("INSERT INTO b SELECT 8, a FROM a UNION ALL SELECT 9, a FROM {values}"),
        "cannot cast type record to a",
    );
    assert_eq!(count(&mut e), "1");
}

#[test]
fn a_cte_in_or_around_a_subquery_named_like_the_type_is_fitted() {
    let mut e = older();
    let unaliased =
        "SELECT '2020-01-01 00:00:00.123456'::timestamp, '{ab}'::varchar[], 'ab'::varchar";
    let aliased = "SELECT '2020-01-01 00:00:00.123456'::timestamp ts, '{ab}'::varchar[] v, \
                   'ab'::varchar w";
    let values =
        "VALUES ('2020-01-01 00:00:00.123456'::timestamp, '{ab}'::varchar[], 'ab'::varchar)";
    for (k, sql) in [
        (
            10,
            format!("INSERT INTO b VALUES (10, (WITH a AS ({unaliased}) SELECT a FROM a))"),
        ),
        (
            11,
            format!("INSERT INTO b VALUES (11, (WITH a AS ({values}) SELECT a FROM a))"),
        ),
        (
            12,
            format!("WITH a AS ({aliased}) INSERT INTO b VALUES (12, (SELECT a FROM a))"),
        ),
        (
            13,
            format!("WITH a AS ({unaliased}) INSERT INTO b VALUES (13, (SELECT a FROM a))"),
        ),
    ] {
        ok(&mut e, &sql);
        assert_eq!(
            one(&mut e, &format!("SELECT r FROM b WHERE k = {k}")),
            "(\"2020-01-01 00:00:00.12\",{ab},ab)",
            "{sql}"
        );
    }
}

#[test]
fn a_schema_qualified_table_beside_a_cte_of_its_name_gives_its_row() {
    let mut e = older();
    ok(
        &mut e,
        "WITH b AS (SELECT 1 AS z) INSERT INTO bc SELECT 1, x FROM public.b x",
    );
    ok(
        &mut e,
        "WITH b AS (SELECT 1 AS z) INSERT INTO bc SELECT 2, b FROM public.b",
    );
    let row = format!("(1,\"{}\")", STORED.replace('"', "\"\""));
    assert_eq!(
        one(&mut e, "SELECT r FROM bc ORDER BY k"),
        format!("{row},{row}")
    );
}

#[test]
fn a_row_variable_of_a_namesake_type_in_another_schema_fits_the_row() {
    let mut e = older();
    ok(&mut e, "CREATE SCHEMA s2");
    ok(
        &mut e,
        "CREATE TYPE s2.a AS (ts timestamp(2), v varchar(3)[], w varchar(1))",
    );
    ok(
        &mut e,
        "CREATE FUNCTION g() RETURNS text LANGUAGE plpgsql AS \
         $$ DECLARE x b; r s2.a; BEGIN SELECT * INTO x FROM b WHERE k = 1; \
         r := x.r; RETURN r::text; END $$",
    );
    refused(
        &mut e,
        "SELECT g()",
        "value too long for type character varying(",
    );
    // each of two namesake types keeps its own fields
    ok(
        &mut e,
        "CREATE FUNCTION h() RETURNS text LANGUAGE plpgsql AS \
         $$ DECLARE p a; q s2.a; BEGIN p := ROW('2020-01-01', '{ab}', 'abc'); \
         q := ROW('2020-01-01', '{ab}', 'abc'); RETURN q::text; END $$",
    );
    refused(
        &mut e,
        "SELECT h()",
        "value too long for type character varying(1)",
    );
}

#[test]
fn a_temporary_tables_row_is_of_its_row_type() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TEMP TABLE rr (a int, b text)");
    ok(&mut e, "INSERT INTO rr VALUES (1, 'x'), (2, 'y')");
    assert_eq!(one(&mut e, "SELECT (array(SELECT rr FROM rr))[1].b"), "x");
}
