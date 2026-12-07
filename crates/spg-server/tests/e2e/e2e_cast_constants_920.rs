//! A string constant under a cast is read as its type when PostgreSQL 18.6
//! analyses the statement, before any row: on an empty table, and in a
//! statement with no FROM. SPG read it with a looser conversion of its own,
//! which dropped a numeric's typmod, never looked a reg name up and let a
//! smallint or a double overflow, so these answered zero rows.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

/// `CODE message @position` of the error a statement raises.
fn refusal(s: &mut TcpStream, sql: &str) -> String {
    let msgs = query(s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    let get = |c| field(&e.body, c).unwrap_or_default();
    format!("{} {} @{}", get(b'C'), get(b'M'), get(b'P'))
}

#[test]
fn a_cast_constant_is_read_before_any_row() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table e (a int, n numeric, r regclass)");
    for (sql, want) in [
        (
            "select '12'::numeric(3,2) from e",
            "22003 numeric field overflow @",
        ),
        (
            "select n = '12'::numeric(3,2) from e",
            "22003 numeric field overflow @",
        ),
        (
            "select 'nosuch'::regclass from e",
            "42P01 relation \"nosuch\" does not exist @8",
        ),
        (
            "select r = 'nosuch'::regclass from e",
            "42P01 relation \"nosuch\" does not exist @12",
        ),
        (
            "select '99999'::int2 from e",
            "22003 value \"99999\" is out of range for type smallint @8",
        ),
        (
            "select 'nosuch'::regtype from e",
            "42704 type \"nosuch\" does not exist @8",
        ),
        (
            "select 'nosuch(int)'::regprocedure from e",
            "42883 function \"nosuch(int)\" does not exist @8",
        ),
        (
            "select '1e400'::float8 from e",
            "22003 \"1e400\" is out of range for type double precision @8",
        ),
        (
            "select '{1,2'::int[] from e",
            "22P02 malformed array literal: \"{1,2\" @8",
        ),
        (
            "select '12'::numeric(3,2)",
            "22003 numeric field overflow @",
        ),
    ] {
        assert_eq!(refusal(&mut s, sql), want, "{sql}");
    }
    // one that reads is answered over no rows
    ok(
        &mut s,
        "select '1.5'::numeric(3,2), 'abc'::varchar(2) from e",
    );
    // void and a single-value placeholder read any string, as PG's do
    ok(
        &mut s,
        "select 'x'::void, 'x'::anyelement, 'x'::unknown from e",
    );
    assert_eq!(
        crate::e2e_drop_column_920::one(
            &mut s,
            "select pg_typeof(1::anyelement)::text || pg_typeof('x'::anycompatible)::text"
        ),
        "integerunknown"
    );
}

#[test]
fn bigint_text_cast_accepts_the_signed_decimal_bounds() {
    use crate::e2e_drop_column_920::one;

    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let min = i64::MIN.to_string();
    let max = i64::MAX.to_string();
    for (sql, expected) in [
        ("SELECT '-9223372036854775808'::bigint", &min),
        (
            "SELECT CAST(E' \\t-0009223372036854775808 \\n' AS bigint)",
            &min,
        ),
        ("SELECT '+0009223372036854775807'::bigint", &max),
        ("SELECT (-9223372036854775808)::bigint", &min),
    ] {
        assert_eq!(&one(&mut s, sql), expected, "{sql}");
    }
    ok(&mut s, "CREATE TABLE t (v bigint, raw text)");
    ok(&mut s, "INSERT INTO t VALUES (-9223372036854775808, '0')");
    ok(
        &mut s,
        "INSERT INTO t VALUES ('-9223372036854775808', ' -0009223372036854775808 ')",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM t WHERE v = '-9223372036854775808'"
        ),
        "2"
    );
    assert_eq!(
        one(&mut s, "SELECT CAST(raw AS bigint) FROM t WHERE raw <> '0'"),
        min
    );
    for (input, code, message) in [
        (
            "-9223372036854775809",
            "22003",
            "value \"-9223372036854775809\" is out of range for type bigint",
        ),
        (
            "+9223372036854775808",
            "22003",
            "value \"+9223372036854775808\" is out of range for type bigint",
        ),
        (
            "-922337203685477580x",
            "22P02",
            "invalid input syntax for type bigint: \"-922337203685477580x\"",
        ),
    ] {
        let sql = format!("SELECT '{input}'::bigint");
        assert_eq!(
            refusal(&mut s, &sql),
            format!("{code} {message} @8"),
            "{sql}"
        );
    }
}
