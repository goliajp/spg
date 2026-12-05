//! 9.2.0 — a timestamptz field of a composite value, once out of its record,
//! is a timestamptz like any other: a field access is typed by the composite
//! type in every function, cast and aggregate that asks; records that become
//! rows (unnest, a function's result, `(c).*` in INSERT and in a routine's
//! query) give plain values; JSON aggregates write the field in the session's
//! zone. Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

const SETUP: &[&str] = &[
    "CREATE TYPE n6_ct AS (t timestamptz, n int)",
    "CREATE TABLE n6_cc (id int, c n6_ct)",
    "INSERT INTO n6_cc VALUES (1, row('2020-01-01 00:00:00+00', 1)), \
     (2, row('2020-07-01 12:00:00+00', 2)), (3, row(NULL, 3)), \
     (4, row('2020-01-01 00:00:00+00', 4))",
    "SET timezone = 'Asia/Tokyo'",
];

fn run(extra: &[&str], cases: &[(&str, &str)]) {
    let dir = unique_dir();
    let (mut child, mut s): (_, TcpStream) = start(&dir);
    for sql in SETUP.iter().chain(extra) {
        ok(&mut s, sql);
    }
    for (sql, want) in cases {
        assert_eq!(ok(&mut s, sql).join(";"), *want, "{sql}");
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn a_field_access_is_typed_by_its_composite_type() {
    run(
        &[],
        &[
            (
                "SELECT date_trunc('day', (c).t), extract(hour from (c).t) FROM n6_cc WHERE id = 2",
                "2020-07-01 00:00:00+09|21",
            ),
            (
                "SELECT (c).t AT TIME ZONE 'UTC', to_char((c).t, 'YYYY-MM-DD HH24:MI TZ') \
                 FROM n6_cc WHERE id = 2",
                "2020-07-01 12:00:00|2020-07-01 21:00 JST",
            ),
            (
                "SELECT pg_typeof((c).t), (c).t::text, (c).t::timestamp FROM n6_cc WHERE id = 1",
                "timestamp with time zone|2020-01-01 09:00:00+09|2020-01-01 09:00:00",
            ),
            (
                "SELECT concat((c).t, '!'), array[(c).t], row((c).t, 1) FROM n6_cc WHERE id = 2",
                r#"2020-07-01 21:00:00+09!|{"2020-07-01 21:00:00+09"}|("2020-07-01 21:00:00+09",1)"#,
            ),
            (
                "SELECT age('2021-01-01 00:00:00+00'::timestamptz, (c).t) FROM n6_cc WHERE id = 1",
                "1 year",
            ),
            (
                "SELECT generate_series((c).t, (c).t + interval '2 hour', interval '1 hour') \
                 FROM n6_cc WHERE id = 1",
                "2020-01-01 09:00:00+09;2020-01-01 10:00:00+09;2020-01-01 11:00:00+09",
            ),
            (
                "SELECT greatest((c).t, '2020-03-01 00:00:00+00') FROM n6_cc WHERE id = 1",
                "2020-03-01 09:00:00+09",
            ),
            // a timestamp or an untyped literal beside the field is read in the session's zone
            (
                "SELECT id FROM n6_cc WHERE (c).t = '2020-01-01 09:00:00' ORDER BY id",
                "1;4",
            ),
            (
                "SELECT id FROM n6_cc WHERE (c).t < '2020-07-01 21:00:00'::timestamp ORDER BY id",
                "1;4",
            ),
            (
                "SELECT id FROM n6_cc WHERE (c).t IN ('2020-07-01 21:00:00') ORDER BY id",
                "2",
            ),
            (
                "SELECT (c).t - '2020-01-01 00:00:00'::timestamp FROM n6_cc WHERE id = 1",
                "09:00:00",
            ),
        ],
    );
}

#[test]
fn a_record_that_becomes_a_row_gives_plain_values() {
    run(
        &[
            "CREATE FUNCTION n6_g2() RETURNS SETOF n6_ct LANGUAGE plpgsql AS $$ \
             DECLARE r n6_ct; BEGIN \
             FOR r IN SELECT (c).t, (c).n FROM n6_cc ORDER BY id LOOP RETURN NEXT r; END LOOP; \
             END $$",
            "CREATE FUNCTION n6_k2() RETURNS n6_ct LANGUAGE plpgsql AS $$ \
             DECLARE r n6_ct; BEGIN \
             SELECT (c).t, (c).n INTO r FROM n6_cc WHERE id = 2; RETURN r; END $$",
        ],
        &[
            (
                "SELECT t + interval '1 day' FROM \
                 unnest(array[row('2020-01-01 00:00:00+00'::timestamptz, 1)::n6_ct])",
                "2020-01-02 09:00:00+09",
            ),
            (
                r#"SELECT jsonb_populate_record(null::n6_ct, '{"t":"2020-01-01T00:00:00+00:00","n":5}')"#,
                r#"("2020-01-01 09:00:00+09",5)"#,
            ),
            (
                "SELECT t + interval '1 hour' FROM n6_g2()",
                "2020-01-01 10:00:00+09;2020-07-01 22:00:00+09;NULL;2020-01-01 10:00:00+09",
            ),
            (
                "SELECT t + interval '1 hour' FROM n6_k2()",
                "2020-07-01 22:00:00+09",
            ),
        ],
    );
}

#[test]
fn a_row_star_expands_in_insert_and_in_a_routine() {
    run(
        &[
            "CREATE TABLE n6_flat (t timestamptz, n int)",
            "CREATE FUNCTION n6_g() RETURNS SETOF n6_ct LANGUAGE plpgsql AS $$ \
             DECLARE r n6_ct; BEGIN \
             FOR r IN SELECT (c).* FROM n6_cc ORDER BY id LOOP RETURN NEXT r; END LOOP; \
             END $$",
            "CREATE FUNCTION n6_k() RETURNS n6_ct LANGUAGE plpgsql AS $$ \
             DECLARE r n6_ct; BEGIN \
             SELECT (c).* INTO r FROM n6_cc WHERE id = 2; RETURN r; END $$",
        ],
        &[
            ("INSERT INTO n6_flat SELECT (c).* FROM n6_cc", ""),
            (
                "SELECT t, n FROM n6_flat ORDER BY n",
                "2020-01-01 09:00:00+09|1;2020-07-01 21:00:00+09|2;NULL|3;2020-01-01 09:00:00+09|4",
            ),
            (
                "SELECT * FROM n6_g()",
                "2020-01-01 09:00:00+09|1;2020-07-01 21:00:00+09|2;NULL|3;2020-01-01 09:00:00+09|4",
            ),
            ("SELECT n6_k()", r#"("2020-07-01 21:00:00+09",2)"#),
        ],
    );
}

#[test]
fn an_aggregate_of_a_field_keeps_its_zone() {
    run(
        &[],
        &[
            (
                "SELECT (c).t, count(*) FROM n6_cc GROUP BY (c).t ORDER BY 1",
                "2020-01-01 09:00:00+09|2;2020-07-01 21:00:00+09|1;NULL|1",
            ),
            (
                "SELECT max((c).t), min((c).t) FROM n6_cc",
                "2020-07-01 21:00:00+09|2020-01-01 09:00:00+09",
            ),
            (
                "SELECT jsonb_agg(c ORDER BY id) FROM n6_cc WHERE id < 3",
                r#"[{"n": 1, "t": "2020-01-01T09:00:00+09:00"}, {"n": 2, "t": "2020-07-01T21:00:00+09:00"}]"#,
            ),
            (
                "SELECT jsonb_object_agg(id, c) FROM n6_cc WHERE id = 2",
                r#"{"2": {"n": 2, "t": "2020-07-01T21:00:00+09:00"}}"#,
            ),
            (
                "SELECT ((array_agg(c ORDER BY id))[2]).t + interval '1 hour' FROM n6_cc",
                "2020-07-01 22:00:00+09",
            ),
        ],
    );
}
