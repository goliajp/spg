//! 9.2.0 — a composite type keeps the modifier each field's type declares,
//! as PostgreSQL 18.6 does: `pg_attribute.atttypmod`, `format_type` and
//! `information_schema.attributes` report `timestamp(2)`, `interval(2)`,
//! `numeric(4,1)[]`, and a value cast or assigned to the type is rounded to
//! them. An explicit cast cuts a `varchar(3)` field's text to length, an
//! assignment refuses it (22001). The modifiers survive a restart, with and
//! without a checkpoint. A type 9.1.0 made kept none, and still has none.

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};
use std::net::TcpStream;

fn attributes(s: &mut TcpStream, ty: &str) -> String {
    one(
        s,
        &format!(
            "SELECT string_agg(attname || ':' || atttypmod || ':' || format_type(atttypid, atttypmod), \
             ' ' ORDER BY attnum) FROM pg_attribute WHERE attrelid = '{ty}'::regclass"
        ),
    )
}

// PostgreSQL 18.6's answers to the statements below
const C_ATTRIBUTES: &str = "t:2:timestamp(2) without time zone \
    tz:3:timestamp(3) with time zone tm:1:time(1) without time zone \
    iv:2147418114:interval(2) n:327686:numeric(5,2) na:262149:numeric(4,1)[] \
    v:7:character varying(3) ch:6:character(2) w:1:timestamp(1) without time zone \
    wa:6:character varying(2)[]";
const U_ATTRIBUTES: &str = "a:-1:integer t:1:timestamp(1) without time zone \
    n:196613:numeric(3,1)[]";
const OUTER_ATTRIBUTES: &str = "inner_v:-1:c arr:-1:c[] d:0:timestamp(0) without time zone";
const ROUNDED: &str = "(\"2020-01-01 10:00:00.12\",\"2020-01-01 10:00:00.123+00\",10:00:00.2,\
    00:00:01.13,1.23,\"{1.3,2.3}\",ab,\"x \")";
const STORED: &str = "1|(\"2021-01-01 00:00:00.56\",\"2020-01-01 10:00:00.123+00\",01:02:03.5,\
    00:00:01.13,1.23,{1.3},ab,\"x \",,),2|(\"2020-01-01 10:00:01\",,,,10.00,,xy,,,),\
    5|(,,,,,,abc,,,)";
const INFO: &str = "t|timestamp without time zone|2|NULL|NULL|NULL,\
    tz|timestamp with time zone|3|NULL|NULL|NULL,tm|time without time zone|1|NULL|NULL|NULL,\
    iv|interval|2|NULL|NULL|NULL,n|numeric|NULL|5|2|NULL,na|ARRAY|NULL|NULL|NULL|NULL,\
    v|character varying|NULL|NULL|NULL|3,ch|character|NULL|NULL|NULL|2,\
    w|timestamp without time zone|1|NULL|NULL|NULL,wa|ARRAY|NULL|NULL|NULL|NULL";

fn squeeze(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn a_composite_field_keeps_the_modifier_its_type_declares() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE c AS (t timestamp(2), tz timestamptz(3), tm time(1), iv interval(2), \
         n numeric(5,2), na numeric(4,1)[], v varchar(3), ch char(2))",
        "CREATE TABLE tc (k int, x c)",
        "INSERT INTO tc VALUES (1, ROW('2020-01-01 10:00:00.12345', '2020-01-01 10:00:00.12345+00', \
         '10:00:00.16', '1.126 seconds', 1.2345, '{1.26}', 'ab', 'x'))",
        "INSERT INTO tc VALUES (2, '(\"2020-01-01 10:00:00.999\",,,,9.999,,xy,)')",
        "INSERT INTO tc VALUES (5, ROW(NULL, NULL, NULL, NULL, NULL, NULL, 'abcd', NULL)::c)",
        "UPDATE tc SET x.t = '2021-01-01 00:00:00.555', x.tm = '01:02:03.456' WHERE k = 1",
        "ALTER TYPE c ADD ATTRIBUTE w timestamp(1)",
        "ALTER TYPE c ADD ATTRIBUTE wa varchar(2)[]",
        "CREATE TYPE u AS (a int, t timestamp)",
        "ALTER TYPE u ALTER ATTRIBUTE t TYPE timestamp(1)",
        "ALTER TYPE u ADD ATTRIBUTE n numeric(3,1)[]",
        "CREATE TYPE outer_c AS (inner_v c, arr c[], d timestamp(0))",
    ] {
        ok(&mut s, sql);
    }
    let check = |s: &mut TcpStream| {
        assert_eq!(attributes(s, "c"), squeeze(C_ATTRIBUTES));
        assert_eq!(attributes(s, "u"), squeeze(U_ATTRIBUTES));
        assert_eq!(attributes(s, "outer_c"), OUTER_ATTRIBUTES);
        let info = "SELECT attribute_name, data_type, datetime_precision, numeric_precision, \
                    numeric_scale, character_maximum_length FROM information_schema.attributes \
                    WHERE udt_name = 'c' ORDER BY ordinal_position";
        assert_eq!(one(s, info), INFO);
        assert_eq!(one(s, "SELECT k, x FROM tc ORDER BY k"), STORED);
        let row = "SELECT ROW('2020-01-01 10:00:00.12345', '2020-01-01 10:00:00.12345+00', \
                   '10:00:00.16', '1.126 seconds', 1.2345, '{1.26,2.34}', 'ab', 'x', NULL, NULL)::c";
        assert_eq!(one(s, row), ROUNDED.replace("\"x \")", "\"x \",,)"));
        let text = "SELECT '(\"2020-01-01 10:00:00.12345\",\"2020-01-01 10:00:00.12345+00\",\
                    10:00:00.16,\"1.126 seconds\",1.2345,\"{1.26,2.34}\",ab,x,,)'::c";
        assert_eq!(one(s, text), ROUNDED.replace("\"x \")", "\"x \",,)"));
        let u = "SELECT ROW(1, '2020-01-01 00:00:00.66', '{1.25,9.94}')::u";
        assert_eq!(one(s, u), "(1,\"2020-01-01 00:00:00.7\",\"{1.3,9.9}\")");
        let nested = "SELECT ROW(ROW('2020-01-01 10:00:00.12345', NULL, NULL, NULL, NULL, NULL, \
                      'ab', NULL, NULL, NULL)::c, NULL, '2020-01-01 10:00:00.6')::outer_c";
        assert_eq!(
            one(s, nested),
            "(\"(\"\"2020-01-01 10:00:00.12\"\",,,,,,ab,,,)\",,\"2020-01-01 10:00:01\")"
        );
        let array = "SELECT '{\"(\\\"2020-01-01 10:00:00.12345\\\",,,,,,,,,)\"}'::c[]";
        assert_eq!(
            one(s, array),
            "{\"(\\\"2020-01-01 10:00:00.12\\\",,,,,,,,,)\"}"
        );
    };
    check(&mut s);
    let mut child = across_restarts(&dir, child, check);
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn an_explicit_cast_cuts_a_field_to_length_and_an_assignment_refuses() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE c AS (v varchar(3), ch char(2), e char(3)[], n numeric(3,1)[])",
        "CREATE TABLE tc (k int, x c)",
        "CREATE FUNCTION fc() RETURNS c LANGUAGE sql AS $$ \
         SELECT ROW('abcd', 'x', '{abcd}', NULL)::c $$",
    ] {
        ok(&mut s, sql);
    }
    let cut = "SELECT ROW('abcd', 'xyz', '{abcd}', NULL)::c";
    assert_eq!(one(&mut s, cut), "(abc,xy,{abc},)");
    assert_eq!(one(&mut s, "SELECT fc()"), "(abc,\"x \",{abc},)");
    assert_eq!(one(&mut s, "SELECT (fc()).v"), "abc");
    assert_eq!(
        one(&mut s, "SELECT '(ab,x,\"{ab}\",)'::c"),
        "(ab,\"x \",\"{\"\"ab \"\"}\",)"
    );
    let long = "22001 value too long for type character varying(3)";
    assert_eq!(err(&mut s, "SELECT '(abcd,,,)'::c"), long);
    let sql = "INSERT INTO tc VALUES (1, ROW('abcd', NULL, NULL, NULL))";
    assert_eq!(err(&mut s, sql), long);
    let overflow = "22003 numeric field overflow";
    assert_eq!(
        err(&mut s, "SELECT ROW(NULL, NULL, NULL, '{99.99}')::c"),
        overflow
    );
    let sql = "INSERT INTO tc VALUES (2, ROW('ab', NULL, '{abcd}', NULL))";
    let elem = "22001 value too long for type character(3)";
    assert_eq!(err(&mut s, sql), elem);
    ok(
        &mut s,
        "INSERT INTO tc VALUES (3, ROW('ab', NULL, '{ab}', '{1.25}'))",
    );
    assert_eq!(
        one(&mut s, "SELECT k, x FROM tc ORDER BY k"),
        "3|(ab,,\"{\"\"ab \"\"}\",{1.3})"
    );
    let _ = child.kill();
    let _ = child.wait();
}

/// 9.1.0's own directories, `910-ckpt` checkpointed and `910-wal` not:
///
/// ```text
///   CREATE TYPE c AS (t timestamp(2), tm time(1), iv interval(2), na numeric(4,1)[], v varchar(3))
///   CREATE TABLE tc (k int, x c)
///   INSERT INTO tc VALUES (1, ROW('2020-01-01 10:00:00.12345', '10:00:00.16',
///                                 '1.126 seconds', '{1.26}', 'ab'))
/// ```
///
/// 9.1.0 kept no modifier and rounded nothing; the type still has none
/// after it is opened and after this release's own log is replayed.
#[test]
fn a_composite_an_older_release_made_keeps_no_modifier() {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/composite-typmods");
    let mods = "SELECT string_agg(atttypmod::text, ' ' ORDER BY attnum) FROM pg_attribute \
                WHERE attrelid = 'c'::regclass";
    let row = "SELECT ROW('2020-01-01 10:00:00.12345', '10:00:00.16', NULL, NULL, 'ab')::c";
    for case in ["910-ckpt", "910-wal"] {
        let dir = unique_dir();
        copy_dir(&fixtures.join(case), &dir);
        for round in ["opened", "replayed"] {
            let (mut child, addr) = spawn(&dir);
            let mut s = connect(&addr);
            assert_eq!(one(&mut s, mods), "-1 -1 -1 -1 7", "{case} {round}");
            assert_eq!(
                one(&mut s, "SELECT (x).t, (x).tm, (x).iv FROM tc WHERE k = 1"),
                "2020-01-01 10:00:00.12345|10:00:00.16|00:00:01.126",
                "{case} {round}"
            );
            let want = "(\"2020-01-01 10:00:00.12345\",10:00:00.16,,,ab)";
            assert_eq!(one(&mut s, row), want, "{case} {round}");
            if round == "opened" {
                ok(
                    &mut s,
                    "INSERT INTO tc VALUES (2, ROW(NULL, '01:00:00.55', NULL, NULL, 'x'))",
                );
            }
            assert_eq!(
                one(&mut s, "SELECT (x).tm FROM tc WHERE k = 2"),
                "01:00:00.55",
                "{case} {round}"
            );
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }
}

// PostgreSQL 18.6's atttypmod for each array of a type with a modifier,
// the same for a composite field as for a table column
const ARRAY_ATTRIBUTES: &str = "b:5:bit(5)[] vb:6:bit varying(6)[] \
    v:7:character varying(3)[] c:6:character(2)[] n:262149:numeric(4,1)[] \
    ts:2:timestamp(2) without time zone[] tz:1:timestamp(1) with time zone[] \
    t:3:time(3) without time zone[] tt:2:time(2) with time zone[] \
    i:2147418112:interval(0)[] ih:201392127:interval hour to minute[]";

#[test]
fn an_array_field_has_the_modifier_a_column_of_its_type_has() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let fields = "b bit(5)[], vb varbit(6)[], v varchar(3)[], c char(2)[], \
                  n numeric(4,1)[], ts timestamp(2)[], tz timestamptz(1)[], t time(3)[], \
                  tt timetz(2)[], i interval(0)[], ih interval hour to minute[]";
    ok(&mut s, &format!("CREATE TYPE ca AS ({fields})"));
    ok(&mut s, &format!("CREATE TABLE ta ({fields})"));
    assert_eq!(attributes(&mut s, "ca"), squeeze(ARRAY_ATTRIBUTES));
    // a table column keeps no numeric(p,s)[] modifier yet
    let columns = "SELECT string_agg(attname || ':' || atttypmod || ':' || \
                   format_type(atttypid, atttypmod), ' ' ORDER BY attnum) FROM pg_attribute \
                   WHERE attrelid = 'ta'::regclass AND attnum > 0 AND attname <> 'n'";
    let want = squeeze(ARRAY_ATTRIBUTES).replace(" n:262149:numeric(4,1)[]", "");
    assert_eq!(one(&mut s, columns), want);
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn an_interval_array_field_rounds_its_elements() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE ci AS (i interval(0)[])",
        "CREATE TYPE cia AS (ih interval hour to minute[])",
        "CREATE TABLE ti (k int, x ci)",
        "INSERT INTO ti VALUES (1, ROW(ARRAY['1.5 seconds'::interval]))",
    ] {
        ok(&mut s, sql);
    }
    // PostgreSQL 18.6's answers
    for (sql, want) in [
        (
            "SELECT ROW(ARRAY['1.5 seconds'::interval])::ci",
            "({00:00:02})",
        ),
        (
            "SELECT ROW(ARRAY['1.5 seconds'::interval, '2.4 seconds'])::ci",
            "(\"{00:00:02,00:00:02}\")",
        ),
        ("SELECT '(\"{\"\"1.5 seconds\"\"}\")'::ci", "({00:00:02})"),
        ("SELECT x FROM ti WHERE k = 1", "({00:00:02})"),
        (
            "SELECT ROW(ARRAY['1 day 02:03:04.5'::interval])::cia",
            "(\"{\"\"1 day 02:03:00\"\"}\")",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let _ = child.kill();
    let _ = child.wait();
}
