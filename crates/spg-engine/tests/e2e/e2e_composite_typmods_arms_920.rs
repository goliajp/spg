//! 9.2.0 — a FROM item that names a relation gives rows of that
//! relation's row type, even beside a composite type of the same name
//! earlier on the search path; a UNION one of whose arms answers fresh
//! records is refused; and the FROM items that name no
//! relation (a function, LATERAL, MERGE's source) give rows that are
//! fitted or refused, never copied as records of the column's type.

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

fn b2_rows(e: &mut Engine) -> String {
    one(e, "SELECT k, r FROM b2 ORDER BY k")
}

/// A composite type `ct` whose fields round and cut, and a column of it.
fn namesake() -> Engine {
    let mut e = Engine::new();
    ok(
        &mut e,
        "CREATE TYPE ct AS (ts timestamp(2), v varchar(3)[])",
    );
    ok(&mut e, "CREATE TABLE b2 (k int, r ct)");
    e
}

/// A row beyond `ct`'s modifiers and a row that only rounds, into `rel`.
fn two_rows(e: &mut Engine, rel: &str) {
    ok(
        e,
        &format!(
            "INSERT INTO {rel} VALUES ('2020-01-01 00:00:00.123456', '{{abcdef}}'), \
             ('2020-01-02 00:00:00.123456', '{{ab}}')"
        ),
    );
}

const FITTED: &str = "(\"2020-01-02 00:00:00.12\",{ab})";

#[test]
fn a_temporary_tables_row_beside_a_namesake_type_is_not_the_types() {
    let mut e = namesake();
    ok(&mut e, "CREATE TEMP TABLE ct (ts timestamp, v varchar[])");
    two_rows(&mut e, "ct");
    // PostgreSQL refuses a row of pg_temp.ct for a column of public.ct
    // (42804); SPG never copies it as a record of public.ct, it fits it
    refused(&mut e, "INSERT INTO b2 SELECT 1, ct FROM ct", TOO_LONG);
    refused(&mut e, "INSERT INTO b2 SELECT 2, x FROM ct x", TOO_LONG);
    ok(
        &mut e,
        "INSERT INTO b2 SELECT 3, ct FROM ct WHERE ts > '2020-01-02'",
    );
    ok(
        &mut e,
        "INSERT INTO b2 SELECT 4, x FROM ct x WHERE ts > '2020-01-02'",
    );
    assert_eq!(b2_rows(&mut e), format!("3|{FITTED},4|{FITTED}"));
}

#[test]
fn a_tables_row_earlier_on_the_path_than_a_namesake_type_is_not_the_types() {
    let mut e = namesake();
    ok(&mut e, "CREATE SCHEMA s2");
    ok(&mut e, "CREATE TABLE s2.ct (ts timestamp, v varchar[])");
    two_rows(&mut e, "s2.ct");
    ok(&mut e, "SET search_path = s2, public");
    refused(&mut e, "INSERT INTO b2 SELECT 1, ct FROM ct", TOO_LONG);
    refused(&mut e, "INSERT INTO b2 SELECT 2, ct FROM s2.ct", TOO_LONG);
    ok(
        &mut e,
        "INSERT INTO b2 SELECT 3, ct FROM ct WHERE ts > '2020-01-02'",
    );
    ok(&mut e, "RESET search_path");
    refused(&mut e, "INSERT INTO b2 SELECT 4, ct FROM s2.ct", TOO_LONG);
    assert_eq!(b2_rows(&mut e), format!("3|{FITTED}"));
}

/// A table `a`, a column `r` of its row type, and a row of `a`.
fn table_a() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE a (ts timestamp(2), v varchar(3)[], w varchar(3))",
        "CREATE TABLE b (k int, r a)",
        "INSERT INTO a VALUES ('2020-01-01 00:00:00.1', '{ab}', 'ab')",
    ] {
        ok(&mut e, sql);
    }
    e
}

fn b_count(e: &mut Engine) -> String {
    one(e, "SELECT count(*) FROM b")
}

#[test]
fn a_union_with_an_arm_of_fresh_records_is_refused() {
    let mut e = table_a();
    let long = "ROW('2020-01-01 00:00:00.123456', '{abcdef}', 'abcdef')";
    let short = "ROW('2020-01-01 00:00:00.123456', '{ab}', 'ab')";
    // PostgreSQL: UNION types a and record cannot be matched
    for sql in [
        format!("INSERT INTO b SELECT 8, a FROM a UNION ALL SELECT 9, {long}"),
        format!("INSERT INTO b SELECT 10, a FROM a UNION ALL SELECT 11, {short}"),
        format!("INSERT INTO b SELECT 12, {short} UNION ALL SELECT 13, a FROM a"),
        format!(
            "INSERT INTO b SELECT 14, a FROM a UNION ALL SELECT 15, a FROM a \
             UNION ALL SELECT 16, {long}"
        ),
    ] {
        let res = e.execute(&sql);
        assert!(res.is_err(), "{sql}: {res:?}");
    }
    assert_eq!(b_count(&mut e), "0");
}

#[test]
fn a_union_arm_of_the_types_records_keeps_the_type() {
    let mut e = table_a();
    ok(&mut e, "CREATE TABLE bc (k int, r b)");
    ok(&mut e, "INSERT INTO bc SELECT 1, ROW(1, a)::b FROM a");
    let short = "ROW('2020-01-01 00:00:00.123456', '{ab}', 'ab')";
    // an arm of a field of the type, a CASE over a column of it, NULL or a
    // cast to the type: PostgreSQL takes each as of type a
    for sql in [
        "INSERT INTO b SELECT 17, a FROM a UNION ALL SELECT 18, (bc.r).r FROM bc".into(),
        "INSERT INTO b SELECT 19, a FROM a UNION ALL SELECT 20, \
         CASE WHEN true THEN (bc.r).r END FROM bc"
            .into(),
        "INSERT INTO b SELECT 21, a FROM a UNION ALL SELECT 22, NULL".into(),
        format!("INSERT INTO b SELECT 23, a FROM a UNION ALL SELECT 24, {short}::a"),
    ] {
        ok(&mut e, &sql);
    }
    let kept = "(\"2020-01-01 00:00:00.1\",{ab},ab)";
    assert_eq!(
        one(&mut e, "SELECT k, r FROM b ORDER BY k"),
        format!("17|{kept},18|{kept},19|{kept},20|{kept},21|{kept},22|NULL,23|{kept},24|{ROUNDED}")
    );
}
#[test]
fn a_functions_lateral_or_merge_sources_row_is_never_copied_unfitted() {
    let mut e = table_a();
    for sql in [
        "CREATE FUNCTION fa() RETURNS SETOF a LANGUAGE sql AS $$ SELECT * FROM a $$",
        "CREATE FUNCTION fr() RETURNS SETOF record LANGUAGE sql AS $$ SELECT \
         '2020-01-01 00:00:00.123456'::timestamp, '{abcdef}'::varchar[], 'abcdef'::varchar $$",
    ] {
        ok(&mut e, sql);
    }
    let says = "cannot cast type record to a";
    let lateral = "LATERAL (SELECT x.ts, '{abcdef}'::varchar[], 'abcdef'::varchar)";
    // PostgreSQL refuses each of these the same way
    for sql in [
        "INSERT INTO b SELECT 1, f FROM fr() f(ts timestamp, v varchar[], w varchar)".into(),
        "INSERT INTO b SELECT 2, a FROM fr() a(ts timestamp, v varchar[], w varchar)".into(),
        format!("INSERT INTO b SELECT 3, l FROM a x, {lateral} l"),
        format!("INSERT INTO b SELECT 4, a FROM a x, {lateral} a"),
    ] {
        refused(&mut e, &sql, says);
    }
    // PostgreSQL takes a SETOF a function's row as a row of `a`; SPG
    // refuses it
    refused(&mut e, "INSERT INTO b SELECT 5, f FROM fa() f", says);
    refused(&mut e, "INSERT INTO b SELECT 6, fa FROM fa()", says);
    assert_eq!(b_count(&mut e), "0");
    // MERGE's source row is fitted to the column's type
    let merge = |k: u32, w: &str| {
        format!(
            "MERGE INTO b USING (VALUES ('2020-01-01 00:00:00.123456'::timestamp, \
             '{{ab}}'::varchar[], '{w}'::varchar)) a(ts, v, w) ON false \
             WHEN NOT MATCHED THEN INSERT VALUES ({k}, a)"
        )
    };
    refused(&mut e, &merge(7, "abcdef"), TOO_LONG);
    ok(&mut e, &merge(8, "ab"));
    assert_eq!(one(&mut e, "SELECT r FROM b WHERE k = 8"), ROUNDED);
}
