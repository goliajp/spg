//! 9.2.0 — pgvector's arithmetic and its `sum` and `avg`, as PostgreSQL 18.6
//! with pgvector 0.8 answers them. `vector + vector` was `operator does not
//! exist` (9.1.0 alike), `sum(v)` and `avg(v)` answered 0, and in a window
//! `sum` and `avg` of a vector, an interval or money answered NULL.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

fn err(s: &mut std::net::TcpStream, sql: &str) -> String {
    err_detail(s, sql).0
}

#[test]
fn vector_arithmetic_is_pgvectors() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create extension if not exists vector",
        "create table vl (v vector(2), t text)",
        "insert into vl values ('[1,2]', '[3,4]')",
        "create table h (v vector(2) using half)",
        "insert into h values ('[1.5,2]'), ('[3,4]')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select v * '[0.5,2]', '[1,1]' + v, v - '[1,1]', v || '[9]', '[0]' || v from vl",
            "[0.5,4]|[2,3]|[0,1]|[1,2,9]|[0,1,2]",
        ),
        (
            "select pg_typeof(v || '[9]'), pg_typeof(v * '[1,1]') from vl",
            "vector|vector",
        ),
        ("select v || t from vl", "[1,2][3,4]"),
        ("select '[1,2]'::vector * '[0.5,-3]'::vector", "[0.5,-6]"),
        ("select v + null from vl", "NULL"),
        ("select sum(v), avg(v) from h", "[4.5,6]|[2.25,3]"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    for (sql, want) in [
        (
            "select v + '[1,2,3]' from vl",
            "22000 different vector dimensions 2 and 3",
        ),
        (
            "select '[3e38]'::vector + '[3e38]'::vector",
            "22003 value out of range: overflow",
        ),
        (
            "select '[1e-30]'::vector * '[1e-30]'::vector",
            "22003 value out of range: underflow",
        ),
        (
            "select ('[' || repeat('1,', 15999) || '1]')::vector || '[1]'::vector",
            "54000 vector cannot have more than 16000 dimensions",
        ),
        (
            "select v + t from vl",
            "42883 operator does not exist: vector + text",
        ),
        (
            "select v + 1 from vl",
            "42883 operator does not exist: vector + integer",
        ),
        (
            "select v / v from vl",
            "42883 operator does not exist: vector / vector",
        ),
        (
            "select v % '[1,1]' from vl",
            "42883 operator does not exist: vector % unknown",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    // a halfvec rounds each step to half precision, past 65504 an overflow
    ok(&mut s, "insert into h values ('[40000,1]'), ('[40000,1]')");
    assert_eq!(ok(&mut s, "select avg(v) from h"), ["[20000,2]"]);
    for sql in ["select sum(v) from h", "select v + v from h"] {
        assert_eq!(
            err(&mut s, sql),
            "22003 value out of range: overflow",
            "{sql}"
        );
    }
}

#[test]
fn vector_sums_and_averages_are_pgvectors() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create extension if not exists vector",
        "create table vc (v vector(2), g int)",
        "insert into vc values ('[1,2]', 1), ('[3,4]', 1), ('[5,6]', 2)",
        "create table vs as select sum(v) as s, avg(v) as a from vc",
        "create table vd as select v + v as d, v || '[9]' as c, v * '[2,2]' as m from vc",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select sum(v) from (values ('[1,2]'::vector), (null)) s(v)",
            &["[1,2]"][..],
        ),
        ("select sum(v) from (values (null::vector)) s(v)", &["NULL"]),
        ("select * from vs", &["[9,12]|[3,4]"]),
        (
            "select g, sum(v), avg(v) from vc group by g order by g",
            &["1|[4,6]|[2,3]", "2|[5,6]|[5,6]"],
        ),
        (
            "select attname, format_type(atttypid, atttypmod) from pg_attribute \
             where attrelid in ('vs'::regclass, 'vd'::regclass) and attnum > 0 \
             order by attrelid::regclass::text, attnum",
            &["d|vector", "c|vector", "m|vector", "s|vector", "a|vector"],
        ),
        (
            "select sum(v) over (partition by g), avg(v) over () from vc order by g",
            &["[4,6]|[3,4]", "[4,6]|[3,4]", "[5,6]|[3,4]"],
        ),
        (
            "select sum(i) over (), avg(i) over (order by i) \
             from (values ('1 day'::interval), ('3 hours')) s(i) order by 2",
            &["1 day 03:00:00|03:00:00", "1 day 03:00:00|13:30:00"],
        ),
        (
            "select sum(m) over (), sum(m) over (order by m) \
             from (values (1.5::money), (2::money)) s(m) order by 2",
            &["$3.50|$1.50", "$3.50|$3.50"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    // a single-precision step that overflows fails, though a later row would
    // bring the total back
    for sql in [
        "select sum(v) from (values ('[3e38]'::vector), ('[3e38]'::vector)) s(v)",
        "select sum(v) from (values ('[3e38]'::vector), ('[3e38]'::vector), ('[-3e38]'::vector)) s(v)",
    ] {
        assert_eq!(
            err(&mut s, sql),
            "22003 value out of range: overflow",
            "{sql}"
        );
    }
    // past 100000 rows the sum runs in parallel shards and merges them
    ok(&mut s, "create table vb (v vector)");
    ok(
        &mut s,
        "insert into vb select '[1,2]' from generate_series(1, 200000)",
    );
    assert_eq!(
        ok(&mut s, "select sum(v), avg(v), count(*) from vb"),
        ["[200000,400000]|[1,2]|200000"]
    );
    ok(
        &mut s,
        "insert into vb select '[1,2,3]' from generate_series(1, 200000)",
    );
    assert_eq!(
        err(&mut s, "select sum(v) from vb"),
        "22000 different vector dimensions 2 and 3"
    );
}
