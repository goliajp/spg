//! 9.2.0 — an outer composite column read inside a correlated subquery or
//! a LATERAL body was spliced in as the JSON it is stored as, so comparing
//! it with a record failed with `operator does not exist: record = json`.
//! PostgreSQL 18.6 compares the records. Expected values are PostgreSQL
//! 18.6's.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

const SETUP: [&str; 9] = [
    "create type cp as (x int, y text)",
    "create table j(id int, r cp)",
    "insert into j select i, row(i % 5, (array['a','B'])[i % 2 + 1])::cp \
     from generate_series(1, 20) i",
    "create type cnum as (n numeric, t text)",
    "create table jn(id int, r cnum)",
    "insert into jn values (1, row(1.0,'a')), (2, row(1.00,'a')), (3, row(2,'b')), (4, null), \
     (5, row(null,'a'))",
    "create type cnest as (k int, inner_r cp)",
    "create table jx(id int, r cnest)",
    "insert into jx values (1, row(1, row(1,'a')::cp)), (2, row(1, row(1,'a')::cp)), \
     (3, row(2, row(2,'b')::cp))",
];

const CASES: [(&str, &str); 14] = [
    (
        "select count(*) from j x where exists \
         (select 1 from (select distinct r from j) y where y.r = x.r)",
        "20",
    ),
    (
        "select count(*) from j x join lateral (select x.r as r) y on x.r = y.r",
        "20",
    ),
    (
        "select count(*) from j x where exists (select 1 from j y where y.r = x.r)",
        "20",
    ),
    (
        "select count(*) from j x join lateral (select y.id from j y where y.r = x.r) z on true",
        "40",
    ),
    (
        "select count(*) from j x where exists (select 1 where x.r = row(1,'B')::cp)",
        "2",
    ),
    (
        "select x.id || ':' || y.r from j x join lateral (select x.r as r) y on true \
         where x.id <= 3 order by x.id",
        "1:(1,B),2:(2,a),3:(3,B)",
    ),
    (
        "select count(*) from j x where x.r in (select y.r from j y where y.id = x.id)",
        "20",
    ),
    (
        "select count(*) from jn x where exists (select 1 from jn y where y.r = x.r)",
        "4",
    ),
    (
        "select x.id || ':' || (select count(*) from jn y where y.r = x.r) from jn x order by x.id",
        "1:2,2:2,3:1,4:0,5:1",
    ),
    (
        "select count(*) from jn x join lateral (select x.r as r) y on x.r = y.r",
        "4",
    ),
    (
        "select x.id || ':' || (select count(*) from jx y where y.r = x.r) from jx x order by x.id",
        "1:2,2:2,3:1",
    ),
    (
        "select x.id || ':' || y.v from jx x join lateral (select (x.r).inner_r as v) y on true \
         order by x.id",
        "1:(1,a),2:(1,a),3:(2,b)",
    ),
    (
        "select x.id || ':' || coalesce((select (x.r).t), '-') from jn x order by x.id",
        "1:a,2:a,3:b,4:-,5:a",
    ),
    (
        "select count(*) from j x where not exists (select 1 from j y where y.r = x.r)",
        "0",
    ),
];

#[test]
fn an_outer_composite_column_compares_as_its_record() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    for sql in SETUP {
        ok(&mut s, sql);
    }
    for (sql, want) in CASES {
        assert_eq!(ok(&mut s, sql).join(","), want, "{sql}");
    }
}
