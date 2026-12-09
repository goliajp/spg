//! 9.2.0 — whether a record is already of a row type, and so copied as it
//! is rather than fitted to the fields' modifiers, is a matter of the FROM
//! item or variable it comes from, as PostgreSQL 18.6 decides it: a derived
//! table or a CTE named like the type gives a record of no type, a table
//! under an alias gives its own row type, and a column is found by the
//! qualifier it is written with.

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

/// A record of `a` an older release stored without fitting it, in `b`,
/// whose own rows are of the type `bc.r` holds.
fn older() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE a (ts timestamp(2), v varchar(3)[], w varchar(3))",
        "CREATE TABLE b (k int, r a)",
        "CREATE TABLE bc (k int, r b)",
    ] {
        ok(&mut e, sql);
    }
    e.replay_as_older_release(true);
    ok(
        &mut e,
        "INSERT INTO b VALUES (1, ROW('2020-01-01 00:00:00.123456', ARRAY['abcdef'], 'abc'))",
    );
    ok(&mut e, "INSERT INTO b VALUES (2, NULL)");
    e.replay_as_older_release(false);
    assert_eq!(one(&mut e, "SELECT r FROM b WHERE k = 1"), STORED);
    e
}

const SHORT: &str =
    "SELECT '2020-01-01 00:00:00.1'::timestamp ts, '{ab}'::varchar[] v, 'ab'::varchar w";

#[test]
fn a_derived_table_or_cte_named_like_the_type_gives_no_record_of_it() {
    let mut e = older();
    let says = "cannot cast type record to a";
    refused(
        &mut e,
        &format!("INSERT INTO b SELECT 5, a FROM ({SHORT}) a"),
        says,
    );
    refused(
        &mut e,
        &format!("WITH a AS ({SHORT}) INSERT INTO b SELECT 6, a FROM a"),
        says,
    );
    refused(
        &mut e,
        &format!("WITH x AS ({SHORT}) INSERT INTO b SELECT 7, x FROM x"),
        says,
    );
    assert_eq!(one(&mut e, "SELECT count(*) FROM b"), "2");
}

#[test]
fn a_tables_row_under_an_alias_is_of_its_row_type() {
    let mut e = older();
    ok(&mut e, "INSERT INTO bc SELECT k, x FROM b x WHERE k = 1");
    ok(&mut e, "INSERT INTO bc SELECT 2, b FROM b WHERE k = 1");
    let row = "(1,\"(\"\"2020-01-01 00:00:00.123456\"\",{abcdef},abc)\")";
    assert_eq!(
        one(&mut e, "SELECT r FROM bc ORDER BY k"),
        format!("{row},{row}")
    );
    ok(
        &mut e,
        "INSERT INTO a VALUES ('2020-01-01 00:00:00.1', '{ab}', 'ab')",
    );
    ok(&mut e, "INSERT INTO b SELECT 3, x FROM a x");
    assert_eq!(
        one(&mut e, "SELECT r FROM b WHERE k = 3"),
        "(\"2020-01-01 00:00:00.1\",{ab},ab)"
    );
}

#[test]
fn a_cte_named_like_the_type_in_a_subquery_is_fitted() {
    let mut e = older();
    let cte = "WITH a AS (SELECT '2020-01-01 00:00:00.123456'::timestamp ts, \
               '{ab}'::varchar[] v, 'ab'::varchar w) SELECT a FROM a";
    ok(&mut e, &format!("INSERT INTO b VALUES (8, ({cte}))"));
    assert_eq!(
        one(&mut e, "SELECT r FROM b WHERE k = 8"),
        "(\"2020-01-01 00:00:00.12\",{ab},ab)"
    );
}

#[test]
fn a_qualified_column_of_the_type_is_copied_as_it_is() {
    let mut e = older();
    ok(
        &mut e,
        "MERGE INTO b t USING (SELECT k, r FROM b WHERE k = 1) s ON t.k = 2 \
         WHEN MATCHED THEN UPDATE SET r = s.r",
    );
    ok(
        &mut e,
        "INSERT INTO b SELECT 3, x.r::a FROM b x JOIN b y ON x.k = y.k WHERE x.k = 1",
    );
    // over a join an unqualified column is still found
    ok(
        &mut e,
        "INSERT INTO b SELECT 5, r::a FROM b JOIN (SELECT 1 AS n) y ON k = n",
    );
    ok(&mut e, "INSERT INTO b VALUES (4, NULL)");
    ok(
        &mut e,
        "UPDATE b SET r = (SELECT x.r FROM b x WHERE x.k = 1) WHERE k = 4",
    );
    assert_eq!(
        one(&mut e, "SELECT k, r FROM b ORDER BY k"),
        format!("1|{STORED},2|{STORED},3|{STORED},4|{STORED},5|{STORED}")
    );
}

#[test]
fn a_row_variable_given_one_of_its_type_copies_it() {
    let mut e = older();
    // a row of `b` holds its record of `a` as stored; `r` and `s` take it as it is
    ok(
        &mut e,
        "CREATE FUNCTION g(n int) RETURNS text LANGUAGE plpgsql AS \
         $$ DECLARE x b; r a; s a; BEGIN SELECT * INTO x FROM b WHERE k = n; \
         r := x.r; s := r; RETURN r::text || '|' || s::text; END $$",
    );
    assert_eq!(one(&mut e, "SELECT g(1)"), format!("{STORED}|{STORED}"));
    // a ROW is fitted
    ok(
        &mut e,
        "CREATE FUNCTION h() RETURNS text LANGUAGE plpgsql AS \
         $$ DECLARE r a; BEGIN r := ROW('2020-01-01 00:00:00.123456', ARRAY['ab'], 'ab'); \
         RETURN r::text; END $$",
    );
    assert_eq!(
        one(&mut e, "SELECT h()"),
        "(\"2020-01-01 00:00:00.12\",{ab},ab)"
    );
}
