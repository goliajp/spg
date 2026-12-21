//! 9.2.0 — a type written with its modifier before a string, `time(3) '12:00'`,
//! is the string cast to that type. SPG read only the bare `time '12:00'` and
//! answered a syntax error at the string for the others. Every expected answer
//! is PostgreSQL 18.6's to the same statement.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::{at, query, refused};
use crate::e2e_table_locks_920::unique_dir;
use crate::e2e_timestamp_column_precision_920::{answered, described, extended};

#[test]
fn a_modified_type_before_a_string_is_its_literal() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    for (sql, want) in [
        ("SELECT time(3) '12:34:56.1234567'", "12:34:56.123"),
        ("SELECT time (0) '12:34:56.5'", "12:34:57"),
        (
            "SELECT timestamp(3) '2020-01-01 12:34:56.1234567'",
            "2020-01-01 12:34:56.123",
        ),
        (
            "SELECT timestamp(0) with time zone '2020-01-01 12:34:56.5+00' \
             = '2020-01-01 12:34:57+00'::timestamptz",
            "t",
        ),
        (
            "SELECT time(3) with time zone '12:34:56.1234567+09'",
            "12:34:56.123+09",
        ),
        (
            "SELECT time(3) without time zone '12:34:56.1234567'",
            "12:34:56.123",
        ),
        ("SELECT timetz(3) '12:34:56.1234567+09'", "12:34:56.123+09"),
        (
            "SELECT timestamptz(3) '2020-01-01 12:34:56.1234567+00' \
             = '2020-01-01 12:34:56.123+00'::timestamptz",
            "t",
        ),
        ("SELECT interval(3) '1.23456 s'", "00:00:01.235"),
        ("SELECT varchar(2) 'abc'", "ab"),
        ("SELECT character varying(2) 'abc'", "ab"),
        ("SELECT char(3) 'ab' || '|'", "ab|"),
        ("SELECT numeric(4,1) '12.34'", "12.3"),
        ("SELECT numeric(4,-1) '1234'", "1230"),
        ("SELECT bit(3) '101'", "101"),
        ("SELECT bit(3) '1010'", "101"),
        ("SELECT bit varying(2) '101'", "10"),
        ("SELECT pg_catalog.varchar(2) 'abc'", "ab"),
        ("SELECT pg_catalog.interval(6) '1'", "1 mon"),
        (
            "SELECT time(3) '12:34:56.1234567' + interval(1) '1.26 s'",
            "12:34:57.423",
        ),
        (
            "SELECT time(3) '12:34:56.1234'::text || 'x'",
            "12:34:56.123x",
        ),
        (
            "SELECT pg_typeof(time(3) '12:00') || ',' || pg_typeof(timestamp(3) '2020-01-01')",
            "time without time zone,timestamp without time zone",
        ),
        // the spellings read before
        ("SELECT time with time zone '12:34:56+09'", "12:34:56+09"),
        ("SELECT time '12:34:56.7'", "12:34:56.7"),
        ("SELECT interval '1.55' second(1)", "00:00:01.6"),
        ("SELECT interval '1' day", "1 day"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}

#[test]
fn a_precision_over_six_warns_and_is_six() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    for (sql, kind, want) in [
        (
            "SELECT time(7) '12:34:56.1234567'",
            "TIME(7)",
            "12:34:56.123457",
        ),
        (
            "SELECT time(7) without time zone '12:34:56.1234567'",
            "TIME(7)",
            "12:34:56.123457",
        ),
        (
            "SELECT time(7) with time zone '12:34:56.1234567+09'",
            "TIME(7) WITH TIME ZONE",
            "12:34:56.123457+09",
        ),
        (
            "SELECT timestamp(7) '2020-01-01 12:34:56.1234567'",
            "TIMESTAMP(7)",
            "2020-01-01 12:34:56.123457",
        ),
        (
            "SELECT interval(7) '1.2345678 s'",
            "INTERVAL(7)",
            "00:00:01.234568",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
        let warning = described(&format!("{kind} precision reduced to maximum allowed, 6"));
        // PostgreSQL also places the warning at the type name; SPG places no cast's yet
        let unplaced = |got: Vec<String>| -> Vec<String> {
            got.iter()
                .map(|m| m.split(" @").next().unwrap().to_string())
                .collect()
        };
        assert_eq!(
            unplaced(answered(&query(&mut s, sql))),
            [warning.clone(), "COMPLETE SELECT 1".into()],
            "{sql}"
        );
        let (parsed, executed) = extended(&mut s, sql);
        assert_eq!(unplaced(parsed), [warning], "{sql}");
        assert_eq!(executed, ["COMPLETE SELECT 1"], "{sql}");
    }
}

#[test]
fn a_refused_literal_is_placed_as_postgres_places_it() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    for (sql, code, message, place) in [
        (
            "SELECT time(3) 'x'",
            "22007",
            "invalid input syntax for type time: \"x\"",
            "'x'",
        ),
        (
            "SELECT timestamp(3) 'x'",
            "22007",
            "invalid input syntax for type timestamp: \"x\"",
            "'x'",
        ),
        (
            "SELECT interval(3) 'x'",
            "22007",
            "invalid input syntax for type interval: \"x\"",
            "'x'",
        ),
        (
            "SELECT numeric(4,1) 'x'",
            "22P02",
            "invalid input syntax for type numeric: \"x\"",
            "'x'",
        ),
        (
            "SELECT time(-1) '12:00'",
            "42601",
            "syntax error at or near \"-\"",
            "-1",
        ),
        (
            "SELECT time(1.5) '12:00'",
            "42601",
            "syntax error at or near \"1.5\"",
            "1.5",
        ),
        (
            "SELECT varchar(1,2) 'abc'",
            "42601",
            "syntax error at or near \",\"",
            ",2",
        ),
        (
            "SELECT int(3) '5'",
            "42601",
            "syntax error at or near \"(\"",
            "(3",
        ),
        (
            "SELECT varchar(0) 'a'",
            "22023",
            "length for type varchar must be at least 1",
            "varchar",
        ),
        (
            "SELECT nosuch(3) 5",
            "42601",
            "syntax error at or near \"5\"",
            "5",
        ),
    ] {
        assert_eq!(
            refused(&mut s, sql),
            (code.into(), message.into(), Some(at(sql, place))),
            "{sql}"
        );
    }
    // as the cast is: PostgreSQL places this one at the literal too
    let [literal, cast] =
        ["SELECT bit(3) '10x'", "SELECT '10x'::bit(3)"].map(|sql| refused(&mut s, sql));
    assert_eq!(literal, cast);
    assert_eq!(
        (literal.0.as_str(), literal.1.as_str()),
        ("22P02", "\"x\" is not a valid binary digit")
    );
}

#[test]
fn a_list_that_is_no_modifier_or_a_word_that_is_no_type_is_refused() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    for (sql, code, message, place) in [
        (
            "SELECT numeric(4 1) '12.34'",
            "42601",
            "syntax error at or near \"1\"",
            "1)",
        ),
        (
            "SELECT numeric(4,) '12.34'",
            "42601",
            "syntax error at or near \")\"",
            ") ",
        ),
        (
            "SELECT bpchar() 'a'",
            "42601",
            "syntax error at or near \"'a'\"",
            "'a'",
        ),
        (
            "SELECT now() 'x'",
            "42601",
            "syntax error at or near \"'x'\"",
            "'x'",
        ),
        (
            "SELECT numeric(4,1,7) '12.34'",
            "22023",
            "invalid NUMERIC type modifier",
            "numeric",
        ),
        (
            "SELECT timetz(1,2) '12:00+00'",
            "22023",
            "invalid type modifier",
            "timetz",
        ),
        (
            "SELECT timetz(-1) '12:34:56.5+00'",
            "22023",
            "TIME(-1) WITH TIME ZONE precision must not be negative",
            "timetz",
        ),
        (
            "SELECT coalesce(1, 2) 'x'",
            "42601",
            "syntax error at or near \"'x'\"",
            "'x'",
        ),
        (
            "SELECT row(1, 2) 'x'",
            "42601",
            "syntax error at or near \"'x'\"",
            "'x'",
        ),
        (
            "SELECT nullif(1, 2) 'x'",
            "42601",
            "syntax error at or near \"'x'\"",
            "'x'",
        ),
        (
            "SELECT greatest(1, 2) 'x'",
            "42601",
            "syntax error at or near \"'x'\"",
            "'x'",
        ),
        (
            "SELECT least(1, 2) 'x'",
            "42601",
            "syntax error at or near \"'x'\"",
            "'x'",
        ),
        (
            "SELECT substring(1,2) 'x'",
            "42601",
            "syntax error at or near \"'x'\"",
            "'x'",
        ),
        (
            "SELECT xmlconcat(1) 'x'",
            "42601",
            "syntax error at or near \"'x'\"",
            "'x'",
        ),
        (
            "SELECT \"pg_catalog\".numeric(4,1,7) '12.34'",
            "22023",
            "invalid NUMERIC type modifier",
            "\"pg_catalog",
        ),
        (
            "SELECT \"pg_catalog\".timetz(-1) '12:34:56.5+00'",
            "22023",
            "TIME(-1) WITH TIME ZONE precision must not be negative",
            "\"pg_catalog",
        ),
        (
            "SELECT pg_catalog.\"numeric\"(4,1,7) '12.34'",
            "22023",
            "invalid NUMERIC type modifier",
            "pg_catalog",
        ),
    ] {
        assert_eq!(
            refused(&mut s, sql),
            (code.into(), message.into(), Some(at(sql, place))),
            "{sql}"
        );
    }
}

fn stored(s: &mut TcpStream) {
    assert_eq!(one(s, "SELECT * FROM wv"), "12:34:56.123");
    assert_eq!(
        one(s, "SELECT pg_get_viewdef('wv')"),
        " SELECT '12:34:56.1234'::time(3) without time zone AS t;"
    );
    assert_eq!(
        one(s, "SELECT a FROM wp WHERE a = time(2) '01:02:03.456'"),
        "01:02:03.46"
    );
    assert_eq!(
        one(
            s,
            "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'wd'::regclass"
        ),
        "'01:02:03.456'::time(1) without time zone"
    );
    assert_eq!(one(s, "SELECT DISTINCT a FROM wd"), "01:02:03.5");
}

#[test]
fn a_view_a_default_and_a_row_keep_it_across_restarts() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE wp (a time)",
        "CREATE VIEW wv AS SELECT time(3) '12:34:56.1234' AS t",
        "INSERT INTO wp VALUES (time(2) '01:02:03.456')",
        "CREATE TABLE wd (i int, a time DEFAULT time(1) '01:02:03.456')",
        "INSERT INTO wd (i) VALUES (1)",
    ] {
        one(&mut s, sql);
    }
    let child = across_restarts(&dir, child, stored);
    let _guard = crate::common::ChildGuard(child);
    // the default read back from the log and the checkpoint still applies
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    one(&mut s, "INSERT INTO wd (i) VALUES (2)");
    stored(&mut s);
}
