//! 9.2.0 — `+ - * / %` and a unary minus over an oid, or over a string
//! typed as text, varchar or name, are refused from the declared types, as
//! PostgreSQL 18.6 refuses them: SPG added an oid as an integer and
//! answered over an empty table. In a SELECT, an UPDATE, an INSERT and a
//! CHECK alike; an oid still compares with an integer, `jsonb - text`
//! still removes a key, and a quoted literal still reads as a number.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn arithmetic_over_an_oid_or_a_string_is_refused() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table d (o oid, t text, v varchar(5), n name, j jsonb, dt date, i int)",
        "insert into d values (5, 'a', 'b', 'c', '{\"k\": 1}', '2026-01-01', 1)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, refusal) in [
        ("select o + 10 from d", "oid + integer"),
        ("select o + o from d", "oid + oid"),
        ("select o * 2 from d", "oid * integer"),
        ("select o - 1 from d", "oid - integer"),
        ("select 10 + o from d", "integer + oid"),
        ("select o + '1' from d", "oid + unknown"),
        ("select o / 2 from d", "oid / integer"),
        ("select o % 2 from d", "oid % integer"),
        ("select 1::oid + 1", "oid + integer"),
        ("select o + 10 from d where false", "oid + integer"),
        ("select i from d where o + 1 > 3", "oid + integer"),
        ("select i from d order by o * 2", "oid * integer"),
        ("select t + 1 from d", "text + integer"),
        ("select 1 + t from d", "integer + text"),
        ("select t + '1' from d", "text + unknown"),
        ("select v * 2 from d", "character varying * integer"),
        ("select n - 1 from d", "name - integer"),
        ("select dt + t from d", "date + text"),
        ("select t + t from d", "text + text"),
        (
            "select i from d group by i having max(t) + 1 > 0",
            "text + integer",
        ),
        ("update d set i = o + 1", "oid + integer"),
        ("insert into d (i) select o + 1 from d", "oid + integer"),
        (
            "insert into d (o, i) values (1 + 1::oid, 2)",
            "integer + oid",
        ),
        ("create table c (o oid check (o + 1 > 0))", "oid + integer"),
        (
            "alter table d add column y int check (o + 1 > 0)",
            "oid + integer",
        ),
    ] {
        assert_eq!(
            err_detail(&mut s, sql).0,
            format!("42883 operator does not exist: {refusal}"),
            "{sql}"
        );
    }
    for (sql, refusal) in [
        ("select -o from d", "- oid"),
        ("select -t from d", "- text"),
    ] {
        assert_eq!(
            err_detail(&mut s, sql).0,
            format!("42883 operator does not exist: {refusal}"),
            "{sql}"
        );
    }
    // the type of a call, a coalesce or a subquery decides it as a column's does
    for sql in [
        "create function fi(x int) returns int language sql as 'select x'",
        "create function ft(x int) returns text language sql as 'select x::text'",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "select ft(1) + 1",
        "select coalesce(t, 'x') + 1 from d",
        "select (j->>'k') + 1 from d",
        "select upper(t) + 1 from d",
        "select current_setting('max_connections') + 1",
        "select (select t from d) + 1",
        "select (t || 'x') + 1 from d",
        "select substring(t from 1 for 1) + 1 from d",
    ] {
        assert_eq!(
            err_detail(&mut s, sql).0,
            "42883 operator does not exist: text + integer",
            "{sql}"
        );
    }
    for (sql, want) in [
        ("select fi(1) + 1", "2"),
        ("select (case when i > 0 then i end) + 1 from d", "2"),
        ("select coalesce(i, 0) + 1 from d", "2"),
        ("select length(t) + 1 from d", "2"),
        ("select null::int + 1", "NULL"),
        ("select null + 1", "NULL"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    // an operator a user defined under the name answers for its operands
    for sql in [
        "create function tplus(a text, b text) returns text language sql as 'select a || b'",
        "create operator + (leftarg = text, rightarg = text, function = tplus)",
        "create function tneg(a text) returns text language sql as 'select reverse(a)'",
        "create operator - (rightarg = text, function = tneg)",
        "create table u (a text, b text)",
        "insert into u values ('ab', 'c')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(ok(&mut s, "select a + b, -a from u"), ["abc|ba"]);
    // a prefix `-` of the user's leaves the two-operand one as it was
    assert_eq!(
        err_detail(&mut s, "select a - 1 from u where false").0,
        "42883 operator does not exist: text - integer"
    );
    assert_eq!(ok(&mut s, "select o::int8 + 1 from d"), ["6"]);
    assert_eq!(ok(&mut s, "select o = 5, o < 10 from d"), ["t|t"]);
    assert_eq!(ok(&mut s, "select '1' + 1"), ["2"]);
    assert_eq!(
        ok(&mut s, "select j - t, j - 'k' from d"),
        ["{\"k\": 1}|{}"]
    );
    ok(&mut s, "alter table d add column x int check (x + 1 > 0)");
    assert_eq!(ok(&mut s, "select count(*) from d"), ["1"]);
    child.kill().unwrap();
    child.wait().unwrap();
}

// json and jsonb, boolean, uuid, bytea and arrays have no arithmetic
// either, but for the keys and indexes `jsonb -` removes. The refusal of a
// `->` over jsonb named it json, raised by the evaluator once a row was read.
#[test]
fn arithmetic_over_json_bool_uuid_bytea_or_an_array_is_refused() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "create table d (j jsonb, js json, bo boolean, u uuid, by bytea, ia int[], i int)",
    );
    for (sql, refusal) in [
        ("select (j->'a') + 1 from d", "jsonb + integer"),
        ("select j + 1 from d", "jsonb + integer"),
        ("select js + 1 from d", "json + integer"),
        ("select js - 'k' from d", "json - unknown"),
        ("select j * 2 from d", "jsonb * integer"),
        ("select bo + 1 from d", "boolean + integer"),
        ("select u + 1 from d", "uuid + integer"),
        ("select by + 1 from d", "bytea + integer"),
        ("select ia + 1 from d", "integer[] + integer"),
        ("select ia - ia from d", "integer[] - integer[]"),
        ("select 1 + j from d", "integer + jsonb"),
        ("select j - j from d", "jsonb - jsonb"),
        ("select -j from d", "- jsonb"),
        ("select -bo from d", "- boolean"),
    ] {
        assert_eq!(
            err_detail(&mut s, sql).0,
            format!("42883 operator does not exist: {refusal}"),
            "{sql}"
        );
    }
    for sql in [
        "select j - 'k' from d",
        "select j - 1 from d",
        "select j - array['a'] from d",
    ] {
        assert!(ok(&mut s, sql).is_empty(), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
