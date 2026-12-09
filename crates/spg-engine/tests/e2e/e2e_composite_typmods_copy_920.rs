//! 9.2.0 — a record of a row type is fitted to its fields' modifiers where
//! it becomes one: a `ROW(…)`, a record's text, the one field an UPDATE
//! assigns. A record already of the type is copied as it is: a whole
//! column, an array of them, a subquery's answer, the fields an UPDATE does
//! not assign, as PostgreSQL 18.6 does. Records an older release stored
//! beyond the modifiers (`.123456` in a `timestamp(2)`, `abcdef` in a
//! `varchar(3)[]`) used to make each of these refuse with 22001.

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

fn too_long(e: &mut Engine, sql: &str) {
    let err = e.execute(sql).map(|_| ()).unwrap_err().to_string();
    assert!(
        err.contains("value too long for type character varying(3)"),
        "{sql}: {err}"
    );
}

const STORED: &str = "(\"2020-01-01 00:00:00.123456\",{abcdef},abc)";
// the same record as an array element's text
const ELEMENT: &str = "\"(\\\"2020-01-01 00:00:00.123456\\\",{abcdef},abc)\"";

/// Records of `a`, and of `c2` holding one of `c1`, an older release
/// stored without fitting them.
fn older() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE a (ts timestamp(2), v varchar(3)[], w varchar(3))",
        "CREATE TABLE b (k int, r a)",
        "CREATE TABLE ar (k int, xs a[])",
        "CREATE TABLE c1 (ts timestamp(2))",
        "CREATE TABLE c2 (i c1, v varchar(3)[])",
        "CREATE TABLE bn (k int, r c2)",
    ] {
        ok(&mut e, sql);
    }
    e.replay_as_older_release(true);
    for sql in [
        "INSERT INTO b VALUES (1, ROW('2020-01-01 00:00:00.123456', ARRAY['abcdef'], 'abc'))",
        "INSERT INTO b VALUES (2, ROW('2020-01-01', ARRAY['x'], 'y'))",
        &format!("INSERT INTO ar VALUES (1, '{{{ELEMENT}}}')"),
        "INSERT INTO bn VALUES (1, ROW(ROW('2020-01-01 00:00:00.123456'), ARRAY['abcdef']))",
    ] {
        ok(&mut e, sql);
    }
    e.replay_as_older_release(false);
    assert_eq!(one(&mut e, "SELECT r FROM b WHERE k = 1"), STORED);
    e
}

#[test]
fn a_field_assignment_fits_only_the_field_it_assigns() {
    let mut e = older();
    ok(
        &mut e,
        "UPDATE b SET r.ts = '2021-01-01 00:00:00.555555' WHERE k = 1",
    );
    assert_eq!(
        one(&mut e, "SELECT r FROM b WHERE k = 1"),
        "(\"2021-01-01 00:00:00.56\",{abcdef},abc)"
    );
    too_long(&mut e, "UPDATE b SET r.w = 'xyzw' WHERE k = 1");
    too_long(&mut e, "UPDATE b SET r.v = ARRAY['xyzw'] WHERE k = 1");
    ok(&mut e, "UPDATE b SET r.w = 'xy' WHERE k = 1");
    ok(
        &mut e,
        "UPDATE b SET r.ts = '2020-01-01 00:00:00.123456', r.w = 'abc' WHERE k = 1",
    );
    assert_eq!(
        one(&mut e, "SELECT r FROM b WHERE k = 1"),
        "(\"2020-01-01 00:00:00.12\",{abcdef},abc)"
    );
}

#[test]
fn a_whole_record_of_the_type_is_copied_as_it_is() {
    let mut e = older();
    ok(
        &mut e,
        "UPDATE b SET r = (SELECT r FROM b WHERE k = 1) WHERE k = 2",
    );
    ok(&mut e, "INSERT INTO b SELECT 3, r FROM b WHERE k = 1");
    assert_eq!(
        one(&mut e, "SELECT k, r FROM b ORDER BY k"),
        format!("1|{STORED},2|{STORED},3|{STORED}")
    );
    // a cast to the type it already has changes nothing
    assert_eq!(one(&mut e, "SELECT r::a FROM b WHERE k = 1"), STORED);
}

#[test]
fn a_row_or_a_records_text_is_fitted() {
    let mut e = older();
    too_long(
        &mut e,
        "INSERT INTO b VALUES (4, ROW('2020-01-01 00:00:00.123456', ARRAY['ab'], 'abcdef'))",
    );
    too_long(
        &mut e,
        "INSERT INTO b VALUES (4, ROW('2020-01-01 00:00:00.123456', ARRAY['abcdef'], 'ab'))",
    );
    too_long(
        &mut e,
        "INSERT INTO b VALUES (4, '(\"2020-01-01 00:00:00.123456\",{ab},abcdef)')",
    );
    ok(
        &mut e,
        "INSERT INTO b VALUES (4, ROW('2020-01-01 00:00:00.123456', ARRAY['ab'], 'ab'))",
    );
    assert_eq!(
        one(&mut e, "SELECT r FROM b WHERE k = 4"),
        "(\"2020-01-01 00:00:00.12\",{ab},ab)"
    );
}

#[test]
fn an_array_of_records_of_the_type_is_copied_as_it_is() {
    let mut e = older();
    ok(&mut e, "INSERT INTO ar SELECT 2, xs FROM ar WHERE k = 1");
    ok(
        &mut e,
        "INSERT INTO ar SELECT 3, ARRAY[r] FROM b WHERE k = 1",
    );
    ok(&mut e, "INSERT INTO ar VALUES (4, NULL)");
    ok(
        &mut e,
        "UPDATE ar SET xs = (SELECT xs FROM ar WHERE k = 1) WHERE k = 4",
    );
    let stored = format!("{{{ELEMENT}}}");
    assert_eq!(
        one(&mut e, "SELECT k, xs FROM ar ORDER BY k"),
        format!("1|{stored},2|{stored},3|{stored},4|{stored}")
    );
    ok(
        &mut e,
        "UPDATE ar SET xs[1].ts = '2021-01-01 00:00:00.555555' WHERE k = 1",
    );
    assert_eq!(
        one(&mut e, "SELECT xs FROM ar WHERE k = 1"),
        "{\"(\\\"2021-01-01 00:00:00.56\\\",{abcdef},abc)\"}"
    );
    too_long(&mut e, "UPDATE ar SET xs[1].w = 'xyzw' WHERE k = 1");
}

#[test]
fn an_array_of_record_texts_or_cast_rows_is_fitted() {
    let mut e = older();
    too_long(
        &mut e,
        "INSERT INTO ar VALUES (5, '{\"(\\\"2020-01-01 00:00:00.123456\\\",{abcdef},ab)\"}')",
    );
    ok(
        &mut e,
        "INSERT INTO ar VALUES (5, ARRAY[ROW('2020-01-01 00:00:00.123456', ARRAY['abcdef'], 'ab')::a])",
    );
    ok(
        &mut e,
        "INSERT INTO ar VALUES (6, ARRAY[ROW('2020-01-01 00:00:00.123456', ARRAY['ab'], 'ab')]::a[])",
    );
    assert_eq!(
        one(&mut e, "SELECT k, xs FROM ar WHERE k >= 5 ORDER BY k"),
        "5|{\"(\\\"2020-01-01 00:00:00.12\\\",{abc},ab)\"},\
         6|{\"(\\\"2020-01-01 00:00:00.12\\\",{ab},ab)\"}"
    );
}

#[test]
fn a_nested_record_of_its_type_is_copied_as_it_is() {
    let mut e = older();
    let inner = "(\"\"2020-01-01 00:00:00.123456\"\")";
    ok(&mut e, "UPDATE bn SET r.v = ARRAY['xy'] WHERE k = 1");
    assert_eq!(
        one(&mut e, "SELECT r FROM bn WHERE k = 1"),
        format!("(\"{inner}\",{{xy}})")
    );
    ok(&mut e, "INSERT INTO bn SELECT 2, r FROM bn WHERE k = 1");
    ok(
        &mut e,
        "INSERT INTO bn VALUES (3, ROW(ROW('2020-01-01 00:00:00.123456'), ARRAY['ab']))",
    );
    ok(
        &mut e,
        "INSERT INTO bn VALUES (4, ROW((SELECT r FROM bn WHERE k = 1).i, ARRAY['ab']))",
    );
    assert_eq!(
        one(&mut e, "SELECT k, r FROM bn ORDER BY k"),
        format!(
            "1|(\"{inner}\",{{xy}}),2|(\"{inner}\",{{xy}}),\
             3|(\"(\"\"2020-01-01 00:00:00.12\"\")\",{{ab}}),4|(\"{inner}\",{{ab}})"
        )
    );
}

/// A record copied through a query keeps a timestamptz field the instant
/// it was, though a session zone reads it.
#[test]
fn a_copied_record_keeps_its_zoned_field() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TABLE tzr (t timestamptz, n int)");
    ok(&mut e, "CREATE TABLE tb (k int, r tzr)");
    ok(&mut e, "SET TIME ZONE 'Asia/Tokyo'");
    ok(
        &mut e,
        "INSERT INTO tb VALUES (1, ROW('2020-07-01 12:00:00+00', 1))",
    );
    ok(&mut e, "INSERT INTO tb SELECT 2, r FROM tb WHERE k = 1");
    ok(&mut e, "INSERT INTO tb VALUES (3, NULL)");
    ok(
        &mut e,
        "UPDATE tb SET r = (SELECT r FROM tb WHERE k = 1) WHERE k = 3",
    );
    // the engine's own text form of an instant is UTC's
    let r = "(\"2020-07-01 12:00:00+00\",1)";
    assert_eq!(
        one(&mut e, "SELECT k, r FROM tb ORDER BY k"),
        format!("1|{r},2|{r},3|{r}")
    );
    let same = "SELECT count(*) FROM tb WHERE (r).t = '2020-07-01 21:00:00+09'";
    assert_eq!(one(&mut e, same), "3");
}
