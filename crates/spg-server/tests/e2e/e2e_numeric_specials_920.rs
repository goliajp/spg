//! 9.2.0 — NaN, the infinities and a numeric past 38 digits sort, group,
//! deduplicate and cast as PostgreSQL 18.6 does. A comparison of a special
//! with such a numeric fell through to an arbitrary order, so `ORDER BY`
//! put NaN below 1e39 and `max` chose 1e39 over NaN; the grouping and
//! UNION keys ignored a special's kind, so NaN, the infinities and 0 were
//! one group; a numeric past an integer's range was refused as
//! `cannot cast numeric to int`, and `numeric[]::text[]` was refused.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn numeric_specials_order_group_and_cast_as_postgresql_does() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    let e39 = format!("1{}", "0".repeat(39));
    for (sql, want) in [
        (
            "select x from (values ('NaN'::numeric), (1e39), (2)) v(x) order by x",
            vec![String::from("2"), e39.clone(), String::from("NaN")],
        ),
        (
            "select x from (values (1e39), ('NaN'::numeric), (2)) v(x) order by x desc",
            vec![String::from("NaN"), e39.clone(), String::from("2")],
        ),
        (
            "select x from (values ('Infinity'::numeric), (1e39)) v(x) order by x",
            vec![e39.clone(), String::from("Infinity")],
        ),
        (
            "select x from (values ('-Infinity'::numeric), (-1e39)) v(x) order by x",
            vec![String::from("-Infinity"), format!("-{e39}")],
        ),
        (
            "select max(x) from (values ('NaN'::numeric), (1e39)) v(x)",
            vec![String::from("NaN")],
        ),
        (
            "select min(x), max(x) from (values ('-Infinity'::numeric), (-1e39), (1e39)) v(x)",
            vec![format!("-Infinity|{e39}")],
        ),
        (
            "select x from (select 'NaN'::numeric union select 0) s(x) order by x",
            vec![String::from("0"), String::from("NaN")],
        ),
        (
            "select x from (select 1e39 union select 1e39::numeric(41,1)) s(x)",
            vec![e39.clone()],
        ),
        (
            "with recursive r(x) as (select 1e39 union select 1e39::numeric(41,1) from r) \
             select x from r",
            vec![e39.clone()],
        ),
        (
            "with recursive r(x) as (select 'NaN'::numeric union select 0::numeric from r) \
             select x from r",
            vec![String::from("NaN"), String::from("0")],
        ),
        (
            "select count(distinct x) from (values ('NaN'::numeric), (0)) v(x)",
            vec![String::from("2")],
        ),
        (
            "select x, count(*) from (values ('Infinity'::numeric), (0), ('-Infinity'), \
             ('Infinity'), ('NaN'), (0.0)) v(x) group by x order by x",
            vec![
                String::from("-Infinity|1"),
                String::from("0|2"),
                String::from("Infinity|2"),
                String::from("NaN|1"),
            ],
        ),
        (
            "select array[1.5]::text[], array['NaN'::numeric, 1e39]::text[], \
             array[true, false]::text[]",
            vec![format!("{{1.5}}|{{NaN,{e39}}}|{{true,false}}")],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "create table it (a int, b bigint, c smallint)");
    for (sql, want) in [
        ("select 1e20::bigint", "22003 bigint out of range"),
        ("select 1e39::int", "22003 integer out of range"),
        ("select 1e39::bigint", "22003 bigint out of range"),
        (
            "select 40000::numeric::smallint",
            "22003 smallint out of range",
        ),
        (
            "insert into it (a) values (1e10)",
            "22003 integer out of range",
        ),
        (
            "insert into it (b) values (1e39)",
            "22003 bigint out of range",
        ),
    ] {
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
    }
}
