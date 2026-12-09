//! 9.2.0 — only a record whose expression is of the row type is copied
//! as it is; every other record given to the type is fitted to its fields'
//! modifiers or refused, as PostgreSQL 18.6 does, whatever names its fields
//! carry: a populated record, a derived table's, a CTE's, a VALUES list's
//! or a view's row, a PL/pgSQL record, an explicit cast.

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

const TOO_LONG: &str = "value too long for type character varying(3)";
const ROUNDED: &str = "(\"2020-01-01 00:00:00.12\",{ab},ab)";
// a row whose fields carry `a`'s names, beyond its modifiers
const LONG: &str = "SELECT '2020-01-01 00:00:00.123456'::timestamp AS ts, \
                    '{abcdef}'::varchar[] AS v, 'abcdef'::varchar AS w";

fn fresh() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE a (ts timestamp(2), v varchar(3)[], w varchar(3))",
        "CREATE TABLE b (k int, r a)",
        "CREATE TABLE ar (k int, xs a[])",
    ] {
        ok(&mut e, sql);
    }
    e
}

#[test]
fn a_populated_record_is_fitted_to_its_fields() {
    let mut e = fresh();
    refused(
        &mut e,
        "SELECT jsonb_populate_record(null::a, '{\"w\":\"abcdef\"}')",
        TOO_LONG,
    );
    refused(
        &mut e,
        "SELECT json_populate_record(null::a, '{\"v\":[\"abcdef\"]}')",
        TOO_LONG,
    );
    refused(
        &mut e,
        "INSERT INTO b VALUES (1, jsonb_populate_record(null::a, '{\"w\":\"abcdef\"}'))",
        TOO_LONG,
    );
    let fits = "{\"ts\":\"2020-01-01 00:00:00.123456\",\"v\":[\"ab\"],\"w\":\"ab\"}";
    let sql = format!("SELECT jsonb_populate_record(null::a, '{fits}')");
    assert_eq!(one(&mut e, &sql), ROUNDED);
    let sql = format!("INSERT INTO b VALUES (2, jsonb_populate_record(null::a, '{fits}'))");
    ok(&mut e, &sql);
    assert_eq!(one(&mut e, "SELECT r FROM b WHERE k = 2"), ROUNDED);
}

#[test]
fn another_relations_row_is_not_of_the_type() {
    let mut e = fresh();
    // the row of a derived table or a VALUES list is a record of no type,
    // which INSERT … SELECT refuses however its fields fit
    let fits = "SELECT '2020-01-01'::timestamp AS ts, '{ab}'::varchar[] AS v, 'ab'::varchar AS w";
    for sql in [
        format!("INSERT INTO b SELECT 3, x FROM ({LONG}) x"),
        format!("INSERT INTO b SELECT 3, x FROM ({fits}) x"),
        "INSERT INTO b SELECT 5, x FROM (VALUES ('2020-01-01'::timestamp, \
         '{ab}'::varchar[], 'ab'::varchar)) x(ts, v, w)"
            .into(),
        format!("WITH x AS ({LONG}) INSERT INTO b SELECT 4, x FROM x"),
    ] {
        refused(&mut e, &sql, "cannot cast type record to a");
    }
    // a view's row and an array of rows: at least fitted
    ok(&mut e, &format!("CREATE VIEW vw AS {LONG}"));
    refused(&mut e, "INSERT INTO b SELECT 6, vw FROM vw", TOO_LONG);
    let sql = format!("INSERT INTO ar SELECT 7, ARRAY[x] FROM ({LONG}) x");
    let err = e.execute(&sql).map(|_| ()).unwrap_err().to_string();
    assert!(
        err.contains(TOO_LONG) || err.contains("record[]"),
        "{sql}: {err}"
    );
    // UPDATE … FROM assigns the row, fitting it
    ok(&mut e, "INSERT INTO b VALUES (3, NULL)");
    refused(
        &mut e,
        &format!("UPDATE b SET r = x FROM ({LONG}) x WHERE k = 3"),
        TOO_LONG,
    );
    assert_eq!(
        one(&mut e, "SELECT count(*) FROM b WHERE r IS NOT NULL"),
        "0"
    );
    assert_eq!(one(&mut e, "SELECT count(*) FROM ar"), "0");
}

#[test]
fn an_explicit_cast_cuts_a_row_to_the_type() {
    let mut e = fresh();
    let cut = "(\"2020-01-01 00:00:00.12\",{abc},abc)";
    assert_eq!(one(&mut e, &format!("SELECT x::a FROM ({LONG}) x")), cut);
    let row = "ROW('2020-01-01 00:00:00.123456', ARRAY['abcdef'], 'abcdef')";
    assert_eq!(one(&mut e, &format!("SELECT {row}::a")), cut);
    ok(&mut e, &format!("INSERT INTO b VALUES (8, {row}::a)"));
    assert_eq!(one(&mut e, "SELECT r FROM b WHERE k = 8"), cut);
    refused(
        &mut e,
        "SELECT '(\"2020-01-01 00:00:00.123456\",{abcdef},abcdef)'::a",
        TOO_LONG,
    );
}

#[test]
fn a_row_names_no_fields() {
    let mut e = fresh();
    let row = "row(ts => '2020-01-01 00:00:00.123456', v => ARRAY['abcdef'], w => 'abcdef')";
    refused(
        &mut e,
        &format!("SELECT {row}"),
        "syntax error at or near \"=>\"",
    );
    refused(
        &mut e,
        &format!("INSERT INTO b VALUES (9, {row})"),
        "syntax error at or near \"=>\"",
    );
}

#[test]
fn a_plpgsql_record_assigned_to_a_row_variable_is_fitted() {
    let mut e = fresh();
    let block = |w: &str| {
        format!(
            "DO $$ DECLARE x record; r a; BEGIN \
             SELECT '2020-01-01 00:00:00.123456'::timestamp AS ts, '{{ab}}'::varchar[] AS v, \
             '{w}'::varchar AS w INTO x; r := x; INSERT INTO b VALUES (10, r); END $$"
        )
    };
    refused(&mut e, &block("abcdef"), TOO_LONG);
    ok(&mut e, &block("ab"));
    assert_eq!(one(&mut e, "SELECT r FROM b WHERE k = 10"), ROUNDED);
    refused(
        &mut e,
        "DO $$ DECLARE r a; BEGIN r := ROW('2020-01-01', ARRAY['ab'], 'abcdef'); END $$",
        TOO_LONG,
    );
}
