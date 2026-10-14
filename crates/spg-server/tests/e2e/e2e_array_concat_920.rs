//! 9.2.0 — `||` on arrays of every element type, as on PostgreSQL 18.6:
//! two arrays of one type concatenate and an element is appended or
//! prepended. SPG had arms for `text[]`, `int[]` and `bigint[]` only, and
//! every other array went to text concatenation: `'{2020-01-01}'::date[]
//! || '{2021-01-01}'::date[]` answered `{2020-01-01}{2021-01-01}`, typed
//! `text`. `varchar[]` lost its arm during 9.2 development. Arrays of
//! different element types are brought to the type both share, or refused
//! where they share none.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn arrays_of_every_type_concatenate() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT '{2020-01-01}'::date[] || '{2021-01-01}'::date[], \
             pg_typeof('{2020-01-01}'::date[] || '{2021-01-01}'::date[])",
            "{2020-01-01,2021-01-01}|date[]",
        ),
        (
            "SELECT '{1.5}'::numeric[] || '{2.5}'::numeric[]",
            "{1.5,2.5}",
        ),
        ("SELECT '{t}'::bool[] || '{f}'::bool[]", "{t,f}"),
        ("SELECT '{1.5}'::float8[] || '{2}'::float8[]", "{1.5,2}"),
        (
            "SELECT '{1,2}'::smallint[] || '{3}'::smallint[], \
             pg_typeof('{1,2}'::smallint[] || '{3}'::smallint[])",
            "{1,2,3}|smallint[]",
        ),
        ("SELECT '{a}'::varchar[] || '{b}'::varchar[]", "{a,b}"),
        (
            "SELECT '{12:00}'::time[] || '{13:00}'::time[]",
            "{12:00:00,13:00:00}",
        ),
        (
            "SELECT ARRAY['a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::uuid] \
             || ARRAY['a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a12'::uuid]",
            "{a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11,a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a12}",
        ),
        // an element on either side, and an untyped literal
        (
            "SELECT '{2020-01-01}'::date[] || '2021-01-01'::date, \
             '2021-01-01'::date || '{2020-01-01}'::date[], '{1.5}'::numeric[] || 2.5",
            "{2020-01-01,2021-01-01}|{2021-01-01,2020-01-01}|{1.5,2.5}",
        ),
        ("SELECT '{}' || '{2021-01-01}'::date[]", "{2021-01-01}"),
        // an empty ARRAY(subquery) that reads the outer row
        (
            "SELECT array(SELECT now()::date FROM (SELECT 1 AS id) b \
             WHERE b.id = o.id + 10) || '{2021-01-01}'::date[] FROM (SELECT 1 AS id) o",
            "{2021-01-01}",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    // element types brought to the one both sides share
    for (sql, want) in [
        (
            "SELECT ARRAY[1] || ARRAY[2.5], pg_typeof(ARRAY[1] || ARRAY[2.5])",
            "{1,2.5}|numeric[]",
        ),
        (
            "SELECT ARRAY[1] || 3::bigint, pg_typeof(ARRAY[1] || 3::bigint)",
            "{1,3}|bigint[]",
        ),
        (
            "SELECT ARRAY[1] || 2.5, 2.5 || ARRAY[1], pg_typeof(ARRAY[1] || 2.5)",
            "{1,2.5}|{2.5,1}|numeric[]",
        ),
        (
            "SELECT ARRAY[1.5] || ARRAY[2.5::float8], \
             pg_typeof(ARRAY[1.5] || ARRAY[2.5::float8])",
            "{1.5,2.5}|double precision[]",
        ),
        (
            "SELECT ARRAY['2020-01-01'::date] || ARRAY['2020-01-02 03:00'::timestamp]",
            "{\"2020-01-01 00:00:00\",\"2020-01-02 03:00:00\"}",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    // and refused where they share none
    for (sql, types) in [
        (
            "SELECT ARRAY[1.5] || ARRAY['2020-01-01'::date]",
            "numeric[] || date[]",
        ),
        ("SELECT ARRAY[1] || ARRAY[true]", "integer[] || boolean[]"),
        ("SELECT ARRAY[1] || true", "integer[] || boolean"),
        ("SELECT ARRAY[true] || 1", "boolean[] || integer"),
    ] {
        let (code, message, _) = refused(&mut s, sql);
        assert_eq!(
            (code.as_str(), message),
            ("42883", format!("operator does not exist: {types}")),
            "{sql}"
        );
    }
    ok(&mut s, "CREATE TABLE ca (d date[])");
    ok(&mut s, "INSERT INTO ca VALUES ('{2020-01-01}')");
    ok(&mut s, "UPDATE ca SET d = d || '2022-02-02'::date");
    ok(&mut s, "UPDATE ca SET d = '2019-01-01'::date || d");
    assert_eq!(
        one(&mut s, "SELECT d, d[1], array_length(d, 1) FROM ca"),
        "{2019-01-01,2020-01-01,2022-02-02}|2019-01-01|3"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
