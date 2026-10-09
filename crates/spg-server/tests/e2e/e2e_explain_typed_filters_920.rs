//! 9.2.0 — a scan's `Filter:` names its constants' types, as PostgreSQL
//! 18.6 prints the planned expression.
//!
//! SPG printed the WHERE as written: `(d = '2026-01-01')` where PostgreSQL
//! prints `(d = '2026-01-01'::date)`, `(v = 'x')` for a varchar column
//! where it prints `((v)::text = 'x'::text)`, `LIKE` and `IN` as written
//! where it prints `~~` and `= ANY`. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn filter_constants_carry_their_types() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE f (i int, b bigint, n numeric, t text, v varchar(5), c char(3), \
         d date, ts timestamp, tz timestamptz, j jsonb, u uuid, bo boolean)",
    );
    for (cond, want) in [
        ("d = '2026-01-01'", "(d = '2026-01-01'::date)"),
        ("t = 'x'", "(t = 'x'::text)"),
        ("v = 'x'", "((v)::text = 'x'::text)"),
        ("c = 'x'", "(c = 'x'::bpchar)"),
        (
            "ts < '2026-01-01'",
            "(ts < '2026-01-01 00:00:00'::timestamp without time zone)",
        ),
        (
            "tz >= '2026-02-01'",
            "(tz >= '2026-02-01 00:00:00+00'::timestamp with time zone)",
        ),
        ("i = '3'", "(i = 3)"),
        (
            "u = '00000000-0000-0000-0000-000000000000'",
            "(u = '00000000-0000-0000-0000-000000000000'::uuid)",
        ),
        ("bo = true", "bo"),
        ("t LIKE 'a%'", "(t ~~ 'a%'::text)"),
        ("t IN ('a', 'b')", "(t = ANY ('{a,b}'::text[]))"),
        ("'2026-01-01' < d", "('2026-01-01'::date < d)"),
        (r#"j @> '{"a":1}'"#, r#"(j @> '{"a": 1}'::jsonb)"#),
    ] {
        let plan = ok(
            &mut s,
            &format!("EXPLAIN (COSTS OFF) SELECT * FROM f WHERE {cond}"),
        );
        assert_eq!(
            plan,
            ["Seq Scan on f", &format!("  Filter: {want}")],
            "{cond}"
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
