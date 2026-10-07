//! 9.2.0 — a column default prints as PostgreSQL prints it, constants
//! inside the expression included: each carries the type PostgreSQL
//! resolved for it, an interval shows its normalized text, `AT TIME ZONE`
//! and `COALESCE` keep their SQL spelling, a string constant shows the
//! value it converts to, and a NULL default is no default. SPG printed
//! `(ARRAY[])::TEXT[]`,
//! `INTERVAL '30 days'`, `lower('X')` and `timezone('utc', now())`, which
//! a dump copies verbatim. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const COLUMNS: &[(&str, &str, &str)] = &[
    (
        "timestamptz",
        "now() + interval '30 days'",
        "(now() + '30 days'::interval)",
    ),
    (
        "timestamptz",
        "now() - interval '1 hour'",
        "(now() - '01:00:00'::interval)",
    ),
    ("text[]", "ARRAY[]::text[]", "ARRAY[]::text[]"),
    ("text", "lower('X')", "lower('X'::text)"),
    (
        "timestamp",
        "(now() AT TIME ZONE 'utc')",
        "(now() AT TIME ZONE 'utc'::text)",
    ),
    (
        "timestamptz",
        "date_trunc('day', now())",
        "date_trunc('day'::text, now())",
    ),
    ("int", "coalesce(NULL, 1)", "COALESCE(NULL::integer, 1)"),
    ("numeric", "1.5 * 2", "(1.5 * (2)::numeric)"),
    ("text", "concat('a', 'b')", "concat('a', 'b')"),
    ("text", "'a' || 'b'", "('a'::text || 'b'::text)"),
    ("int", "-1", "'-1'::integer"),
    ("text", "md5(random()::text)", "md5((random())::text)"),
    ("date", "CURRENT_DATE", "CURRENT_DATE"),
    ("interval", "'1 hour'::interval", "'01:00:00'::interval"),
    (
        "interval",
        "'-2 days 3 hours'",
        "'-2 days +03:00:00'::interval",
    ),
    (
        "varchar(5)",
        "'x'::character varying",
        "'x'::character varying",
    ),
    ("date", "'2024-1-1'", "'2024-01-01'::date"),
    ("numeric(6,2)", "'1.5'", "1.5"),
    ("numeric", "1e3", "'1000'::numeric"),
    ("numeric", "'7'", "'7'::numeric"),
    ("int", "'7'", "7"),
    ("bigint", "'7'", "'7'::bigint"),
    ("bigint", "5000000000", "'5000000000'::bigint"),
    ("bigint", "-5000000000", "'-5000000000'::bigint"),
    (
        "jsonb",
        "'{\"b\":1,  \"a\":2}'",
        "'{\"a\": 2, \"b\": 1}'::jsonb",
    ),
    ("text[]", "'{a,  b}'", "'{a,b}'::text[]"),
    ("boolean", "'yes'", "true"),
    ("char(3)", "'a'", "'a'::bpchar"),
    (
        "uuid",
        "'A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11'",
        "'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::uuid",
    ),
    ("time", "'1:2'", "'01:02:00'::time without time zone"),
    ("int", "NULL", "<null>"),
    ("int", "NULL::int", "<null>"),
    ("boolean", "true", "true"),
    ("text", "'x'::varchar", "'x'::character varying"),
    (
        "jsonb",
        "jsonb_build_object('k', '{\"b\":1,  \"a\":2}'::jsonb)",
        "jsonb_build_object('k', '{\"a\": 2, \"b\": 1}'::jsonb)",
    ),
    ("text", "pg_typeof('x')::text", "(pg_typeof('x'))::text"),
    (
        "text",
        "format('%s-%s', 'a', 'b')",
        "format('%s-%s'::text, 'a', 'b')",
    ),
    ("int", "length('abc')", "length('abc'::text)"),
    (
        "text",
        "to_char(now(), 'YYYY')",
        "to_char(now(), 'YYYY'::text)",
    ),
    ("date", "'2024-1-1'::date + 1", "('2024-01-01'::date + 1)"),
    ("int", "abs(-5)", "abs('-5'::integer)"),
    ("int", "num_nonnulls('a', 1)", "num_nonnulls('a', 1)"),
    ("numeric", "round(1.234, 2)", "round(1.234, 2)"),
    ("text", "left('abc', 2)", "\"left\"('abc'::text, 2)"),
    (
        "timestamp",
        "'2024-1-1'::timestamp(0)",
        "'2024-01-01 00:00:00'::timestamp(0) without time zone",
    ),
    ("numeric", "'1.5'::numeric(5,2)", "1.5::numeric(5,2)"),
    ("numeric", "1.5::numeric(5,2)", "1.5::numeric(5,2)"),
    ("varchar", "'ab'::varchar(5)", "'ab'::character varying(5)"),
    ("text", "'ab'::char(5)", "'ab'::character(5)"),
    (
        "timestamptz",
        "'2024-01-01 00:00+00'::timestamptz(2)",
        "'2024-01-01 00:00:00+00'::timestamp(2) with time zone",
    ),
    (
        "time",
        "'01:02'::time(3)",
        "'01:02:00'::time(3) without time zone",
    ),
    ("numeric", "'-1.5'::numeric(5,2)", "'-1.5'::numeric(5,2)"),
    ("varbit", "'101'::bit varying(5)", "'101'::bit varying(5)"),
    ("int", "'5'::smallint", "'5'::smallint"),
    ("bigint", "5::bigint", "(5)::bigint"),
    ("numeric", "5::numeric", "(5)::numeric"),
    ("text", "5::text", "(5)::text"),
    ("text", "'x'::char", "'x'::character(1)"),
    ("numeric", "1.5::numeric", "1.5"),
    ("numeric", "'7'::numeric(5,2)", "'7'::numeric(5,2)"),
    ("text", "'ab'::bpchar(5)", "'ab'::character(5)"),
    ("text", "md5('x')", "md5('x'::text)"),
    (
        "text",
        "round('1.5')::text",
        "(round('1.5'::double precision))::text",
    ),
    (
        "text",
        "abs('5')::text",
        "(abs('5'::double precision))::text",
    ),
    ("int", "char_length('ab')", "char_length('ab'::text)"),
    ("text", "1.5::text", "(1.5)::text"),
    (
        "text",
        "to_timestamp('1')::text",
        "(to_timestamp('1'::double precision))::text",
    ),
    (
        "text",
        "age('2024-01-01', '2023-01-01')::text",
        "(age('2024-01-01 00:00:00+00'::timestamp with time zone, '2023-01-01 00:00:00+00'::timestamp with time zone))::text",
    ),
    ("int4range", "int4range('1', '5')", "int4range(1, 5)"),
    (
        "numrange",
        "numrange('1.5', '2')",
        "numrange(1.5, '2'::numeric)",
    ),
];

fn table(name: &str, defaults: &[(&str, String)]) -> String {
    let cols: Vec<String> = defaults
        .iter()
        .enumerate()
        .map(|(i, (ty, d))| format!("c{i} {ty} DEFAULT {d}"))
        .collect();
    format!("CREATE TABLE {name} ({})", cols.join(", "))
}

fn printed(s: &mut std::net::TcpStream, name: &str) -> Vec<String> {
    ok(
        s,
        &format!(
            "SELECT coalesce(column_default, '<null>') FROM information_schema.columns \
             WHERE table_name = '{name}' ORDER BY ordinal_position"
        ),
    )
}

#[test]
fn a_default_prints_and_reparses_as_postgresql_prints_it() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let written: Vec<(&str, String)> = COLUMNS
        .iter()
        .map(|(t, w, _)| (*t, w.to_string()))
        .collect();
    ok(&mut s, &table("dt", &written));
    let want: Vec<String> = COLUMNS.iter().map(|(.., p)| p.to_string()).collect();
    assert_eq!(printed(&mut s, "dt"), want);
    // the printed text, written back, prints the same
    let again: Vec<(&str, String)> = COLUMNS
        .iter()
        .map(|(t, _, p)| (*t, p.replace("<null>", "NULL")))
        .collect();
    ok(&mut s, &table("dt2", &again));
    assert_eq!(printed(&mut s, "dt2"), want);
    assert_eq!(
        one(
            &mut s,
            "INSERT INTO dt DEFAULT VALUES RETURNING c3, c6, c7, c9"
        ),
        "x|1|3.0|ab"
    );
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(printed(s, "dt"), want);
        assert_eq!(printed(s, "dt2"), want);
    });
    let _ = child.kill();
    let _ = child.wait();
}

/// The long type names the printed defaults use are readable casts.
#[test]
fn long_time_type_names_cast() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET TIME ZONE 'UTC'");
    assert_eq!(
        one(
            &mut s,
            "SELECT '01:02'::time without time zone, '01:02+09'::time with time zone, \
             '2024-01-01'::timestamp without time zone, \
             '2024-01-01 00:00+09'::timestamp with time zone, \
             '01:02:03.45+00'::time(2) with time zone, \
             '2024-01-01 00:00:00.555+00'::timestamp(1) with time zone, \
             CAST('01:02' AS time without time zone), \
             pg_typeof('{01:02}'::time with time zone[]), \
             octet_length('ab '::bpchar)"
        ),
        "01:02:00|01:02:00+09|2024-01-01 00:00:00|2023-12-31 15:00:00+00|01:02:03.45+00|\
         2024-01-01 00:00:00.6+00|01:02:00|time with time zone[]|3"
    );
    ok(
        &mut s,
        "CREATE TABLE bp (a char(3) DEFAULT 'a'::bpchar, b bpchar, c bpchar(2))",
    );
    ok(&mut s, "INSERT INTO bp (b, c) VALUES ('ab ', 'x')");
    assert_eq!(
        one(
            &mut s,
            "SELECT a || '|', octet_length(a), octet_length(b), octet_length(c), \
             string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum), \
             pg_typeof('2024-01-01'::timestamptz(1)) FROM bp, pg_attribute \
             WHERE attrelid = 'bp'::regclass AND attnum > 0 GROUP BY 1, 2, 3, 4"
        ),
        "a||3|3|2|character(3),bpchar,character(2)|timestamp with time zone"
    );
    // a bpchar written into text or varchar drops its padding
    ok(
        &mut s,
        "CREATE TABLE tb (a text DEFAULT 'ab'::bpchar(5), b varchar(4) DEFAULT 'xy'::char(4))",
    );
    ok(&mut s, "INSERT INTO tb DEFAULT VALUES");
    assert_eq!(
        one(&mut s, "SELECT octet_length(a), octet_length(b) FROM tb"),
        "2|2"
    );
    // a string argument where only a name overload takes one
    ok(
        &mut s,
        "CREATE TABLE dn (a bigint DEFAULT pg_database_size('postgres'))",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT column_default FROM information_schema.columns WHERE table_name = 'dn'"
        ),
        "pg_database_size('postgres'::name)"
    );
    // a lone string literal where a number is needed is a double precision
    assert_eq!(
        one(
            &mut s,
            "SELECT round('1.5'), abs('5'), to_timestamp('1'), round('1.5'::double precision)"
        ),
        "2|5|1970-01-01 00:00:01+00|2"
    );
    let _ = child.kill();
    let _ = child.wait();
}
