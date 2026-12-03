//! 9.2.0 — an integer stored at 39 decimal places or more: 1 and -1 became
//! the largest i128 at that scale, silently. A numeric with that many places
//! rounded to fewer, or to an integer, overflowed on the way. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_integer_keeps_its_value_at_any_scale() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "SELECT 1::numeric(40,39), (-1)::numeric(45,40), 1::bigint::numeric(40,39), \
             1::smallint::numeric(40,39)",
            "1.000000000000000000000000000000000000000|-1.0000000000000000000000000000000000000000|\
             1.000000000000000000000000000000000000000|1.000000000000000000000000000000000000000",
        ),
        (
            "SELECT 1::numeric(100,50) = 1, 1::numeric(1000,999) = 1",
            "t|t",
        ),
        (
            "CREATE TABLE t (id int, a numeric(50,45), b numeric(65,40) DEFAULT 1)",
            "",
        ),
        ("INSERT INTO t (id, a) VALUES (1, 1), (-1, -1)", ""),
        ("INSERT INTO t (id, a) SELECT 7, 7::bigint", ""),
        (
            "SELECT id FROM t WHERE a = id AND b = 1 ORDER BY id",
            "-1\n1\n7",
        ),
        ("UPDATE t SET a = 1, b = -1", ""),
        ("SELECT count(*) FROM t WHERE a = 1 AND b = -1", "3"),
        (
            "SELECT 12::numeric(40,39)",
            "ERROR:  22003: unsupported: numeric field overflow\nDETAIL:  A field with precision 40, scale 39 \
             must round to an absolute value less than 10^1.",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn many_places_round_to_fewer() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "SELECT 1.5::numeric(39,38)::numeric(5,0), (-1.5)::numeric(39,38)::numeric(5,0), \
             0.9::numeric(38,38)::numeric(3,0), 0.17::numeric(40,39)::numeric(5,1), \
             0.15::numeric(40,39)::numeric(5,0)",
            "2|-2|1|0.2|0",
        ),
        (
            "SELECT 1.6::numeric(39,38)::int, 0.9::numeric(38,38)::int, \
             0.15::numeric(40,39)::bigint, 0.9::numeric(38,38)::money",
            "2|1|0|$0.90",
        ),
        (
            "SELECT round(1.5::numeric(39,38)), round(0.9::numeric(38,38), 0), \
             round(0.16::numeric(45,39), 1), round(0.15::numeric(45,39))",
            "2|1|0.2|0",
        ),
        (
            "SELECT round(6.5::numeric(39,37), -1), round(1.5::numeric(39,38), -1), \
             round(123::numeric, -40), trunc(123::numeric, -2147483648), \
             trunc(16.5::numeric(39,37), -1)",
            "10|0|0|0|10",
        ),
        (
            "SELECT 5::numeric(5,-40), 1249.5::numeric(5,-2), 1.5::numeric(39,38) + 0.5 = 2",
            "0|1200|t",
        ),
        (
            "SELECT pg_typeof(round(6.5::numeric(39,37), -1)), pg_typeof(trunc(1::numeric, -50))",
            "numeric|numeric",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
