//! An untyped string beside an operand of a known type: PostgreSQL 18.6
//! resolves the operator before it reads a row, over all of its operators,
//! the ones SPG does not list in `pg_operator` too. It refuses an operator
//! no candidate fits and one it cannot choose, and reads the string as the
//! operand type of the one it reaches. SPG refused only `date + 'x'` and
//! otherwise answered over no rows, or read the string as the other
//! operand's type: `tm + '1 hour'` failed as time input, `tt + '1 hour'`
//! was answered where PostgreSQL cannot choose.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

/// `CODE message @position | hint` of the error a statement raises.
fn refusal(s: &mut TcpStream, sql: &str) -> String {
    let msgs = query(s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    let get = |c| field(&e.body, c).unwrap_or_default();
    format!("{} {} @{} | {}", get(b'C'), get(b'M'), get(b'P'), get(b'H'))
}

const UNIQUE: &str =
    "Could not choose a best candidate operator. You might need to add explicit type casts.";
const EXISTS: &str = "No operator matches the given name and argument types. You might need to \
                      add explicit type casts.";

#[test]
fn an_untyped_operand_resolves_its_operator_before_any_row() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "set timezone = 'UTC'");
    ok(
        &mut s,
        "create table p (d date, b bool, i int, iv interval, tm time, tt timetz, z timestamptz, \
         ts timestamp, j jsonb, u uuid, pt point, rc regclass)",
    );
    let refused = [
        (
            "select d + '1 day' from p",
            format!("42725 operator is not unique: date + unknown @10 | {UNIQUE}"),
        ),
        (
            "select b + 'x' from p",
            format!("42883 operator does not exist: boolean + unknown @10 | {EXISTS}"),
        ),
        (
            "select 'x' @> i from p",
            format!("42725 operator is not unique: unknown @> integer @12 | {UNIQUE}"),
        ),
        (
            "select i && '1' from p",
            format!("42883 operator does not exist: integer && unknown @10 | {EXISTS}"),
        ),
        (
            "select u * '1' from p",
            format!("42883 operator does not exist: uuid * unknown @10 | {EXISTS}"),
        ),
        (
            "select rc @@ 'x' from p",
            format!("42883 operator does not exist: regclass @@ unknown @11 | {EXISTS}"),
        ),
        (
            "select pt = '(1,1)' from p",
            format!("42883 operator does not exist: point = unknown @11 | {EXISTS}"),
        ),
        (
            "select tt + '1 hour' from p",
            format!("42725 operator is not unique: time with time zone + unknown @11 | {UNIQUE}"),
        ),
        (
            "select iv = 'zz' from p",
            "22007 invalid input syntax for type interval: \"zz\" @13 | ".into(),
        ),
        (
            "select tm < 'zz' from p",
            "22007 invalid input syntax for type time: \"zz\" @13 | ".into(),
        ),
    ];
    for (sql, want) in &refused {
        assert_eq!(refusal(&mut s, sql), *want, "{sql}");
    }
    ok(&mut s, "select tm + '1 hour', j #> '{a}' from p");
    ok(
        &mut s,
        "insert into p values ('2020-01-01', true, 3, '1 day', '10:00', '10:00+02', \
         '2020-01-01 10:00+00', '2020-01-01 10:00', '{\"a\":{\"b\":1}}', null, '(1,1)', null)",
    );
    for (sql, want) in [
        ("select tm + '1 hour' from p", "11:00:00"),
        ("select '1 hour' + tm from p", "11:00:00"),
        ("select j #> '{a}' from p", "{\"b\": 1}"),
        ("select j #>> '{a,b}' from p", "1"),
        ("select pg_typeof(z - z) from p", "interval"),
        (
            "select pg_typeof(tm + ts) from p",
            "timestamp without time zone",
        ),
        ("select pg_typeof(d - d) from p", "integer"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in &refused {
        assert_eq!(refusal(&mut s, sql), *want, "{sql}");
    }
}

/// A polymorphic operand type is bound from the typed operand: beside an
/// int4range, `@>` reads `'[1,2)'` as an int4range and `'5'` as one too,
/// which it is not. SPG compared the string as text and answered false.
#[test]
fn an_untyped_operand_takes_the_type_a_polymorphic_operator_binds() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create table rg (r int4range, m int4multirange, a int[], j jsonb, tm time)",
    );
    // the view writes each string with the type it was read as
    ok(
        &mut s,
        "create view rgv as select j #> '{a}' as x, j #>> '{a,b}' as y, r @> '[1,2)' as z, \
         a || '{3}' as w, tm + '01:00' as t from rg",
    );
    assert_eq!(
        one(&mut s, "select pg_get_viewdef('rgv'::regclass)"),
        " SELECT (j #> '{a}'::text[]) AS x,\n    (j #>> '{a,b}'::text[]) AS y,\n    \
         (r @> '[1,2)'::int4range) AS z,\n    (a || '{3}'::integer[]) AS w,\n    \
         (tm + '01:00:00'::interval) AS t\n   FROM rg;"
    );
    let refused = [
        (
            "select r @> '5' from rg",
            "22P02 malformed range literal: \"5\" @13 | ",
        ),
        (
            "select m @> '5' from rg",
            "22P02 malformed multirange literal: \"5\" @13 | ",
        ),
        (
            "select r = 'zz' from rg",
            "22P02 malformed range literal: \"zz\" @12 | ",
        ),
        (
            "select a || '3' from rg",
            "22P02 malformed array literal: \"3\" @13 | ",
        ),
    ];
    for (sql, want) in refused {
        assert_eq!(refusal(&mut s, sql), want, "{sql}");
    }
    ok(
        &mut s,
        "insert into rg values ('[1,10)', '{[1,10)}', '{1,2}', null, null)",
    );
    for (sql, want) in [
        ("select r @> '[1,2)' from rg", "t"),
        ("select r && '[1,2)' from rg", "t"),
        ("select m && '{[1,2)}' from rg", "t"),
        ("select a @> '{1}' from rg", "t"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in refused {
        assert_eq!(refusal(&mut s, sql), want, "{sql}");
    }
}

/// `~`, `~*` and `SIMILAR TO` are lowered onto calls; their type is still
/// boolean over a NULL operand, as PostgreSQL 18.6 reports it, where SPG
/// answered `unknown`.
#[test]
fn a_pattern_match_over_null_is_a_boolean() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    assert_eq!(
        one(
            &mut s,
            "select concat_ws(',', pg_typeof(null::text ~ 'a'), pg_typeof('a' ~ null::text), \
             pg_typeof(null::text ~* 'a'), pg_typeof(null::text similar to 'a'), \
             pg_typeof(null::text ~ null::text))"
        ),
        "boolean,boolean,boolean,boolean,boolean"
    );
}
