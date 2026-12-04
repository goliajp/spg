//! 9.2.0 — a hash join whose key is a composite column met a table's stored
//! record on one side and a derived table's record on the other, and the
//! two never shared a bucket: `j x join (select distinct r from j) y on
//! x.r = y.r` answered 0 where PostgreSQL 18.6 answers 20. Expected values
//! are PostgreSQL 18.6's for the same statements.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

const SETUP: [&str; 14] = [
    "create type cp as (x int, y text)",
    "create table j(id int, r cp)",
    "insert into j select i, row(i % 5, (array['a','B'])[i % 2 + 1])::cp \
     from generate_series(1, 20) i",
    "create table jn(id int, r cp)",
    "insert into jn values (1, row(null,'a')), (2, row(null,'a')), (3, row(1,null)), \
     (4, null), (5, row(null,null))",
    "create type cn as (a int, c cp)",
    "create table jj(id int, r cn)",
    "insert into jj select i, row(i % 3, row(i % 2, 'q')::cp)::cn from generate_series(1, 12) i",
    "create type cnum as (n numeric, t text)",
    "create table jm(id int, r cnum)",
    "insert into jm values (1, row(1.0, 'a')), (2, row(1.00, 'a')), (3, row(2, 'b'))",
    "create type cts as (t timestamp, s text)",
    "create table jt(id int, r cts)",
    "insert into jt values (1, row('2024-01-01 10:00', 'a')), (2, row('2024-01-01 10:00', 'a')), \
     (3, row('2024-02-01', 'b'))",
];

const CASES: [(&str, &str); 16] = [
    (
        "select count(*) from j x join (select distinct r from j) y on x.r = y.r",
        "20",
    ),
    (
        "select count(*) from (select distinct r from j) y join j x on x.r = y.r",
        "20",
    ),
    (
        "select count(*) from j x join (select r from j) y on x.r = y.r",
        "40",
    ),
    (
        "select count(*) from j x, (select distinct r from j) y where x.r = y.r",
        "20",
    ),
    (
        "select count(*) from j x join (select distinct r from j) y using (r)",
        "20",
    ),
    (
        "select count(*) from j x left join (select distinct r from j) y on x.r = y.r \
         where y.r is null",
        "0",
    ),
    (
        "select count(*) from j x join (values ((1,'B')::cp), ((3,'B')::cp)) y(r) on x.r = y.r",
        "4",
    ),
    (
        "select count(*) from j x join (select r, id from j where id <= 4) y \
         on x.id = y.id and x.r = y.r",
        "4",
    ),
    (
        "select count(*) from (select distinct r from j) y join j x on y.r = x.r \
         join j z on z.r = y.r",
        "40",
    ),
    (
        "select count(*) from jn x join (select distinct r from jn) y on x.r = y.r",
        "4",
    ),
    ("select count(*) from jn x join jn y on x.r = y.r", "6"),
    (
        "select count(*) from jj x join (select distinct r from jj) y on x.r = y.r",
        "12",
    ),
    (
        "select count(*) from jm x join (select distinct r from jm) y on x.r = y.r",
        "3",
    ),
    ("select count(*) from jm x join jm y on x.r = y.r", "5"),
    (
        "select count(*) from jt x join (select distinct r from jt) y on x.r = y.r",
        "3",
    ),
    ("select count(*) from j x join j y on x.r = y.r", "40"),
];

fn run(collate: Option<&str>) {
    let dir = unique_dir();
    let mut b = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire();
    if let Some(c) = collate {
        b = b.env("SPG_LC_COLLATE", c);
    }
    let (child, addrs) = b.spawn();
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    for sql in SETUP {
        ok(&mut s, sql);
    }
    for (sql, want) in CASES {
        assert_eq!(ok(&mut s, sql).join(","), want, "{sql}");
    }
    // a text field that declares its collation
    for sql in [
        "create type ce as (x int, y text collate \"en_US\")",
        "create table je(id int, r ce)",
        "insert into je select i, row(i % 5, (array['a','B'])[i % 2 + 1])::ce \
         from generate_series(1, 20) i",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select count(*) from je x join (select distinct r from je) y on x.r = y.r",
            "20",
        ),
        (
            "select count(*) from je x join (select r from je order by r limit 3) y on x.r = y.r",
            "6",
        ),
    ] {
        assert_eq!(ok(&mut s, sql).join(","), want, "{sql}");
    }
}

#[test]
fn a_stored_record_joins_a_derived_one() {
    run(None);
}

#[test]
fn a_stored_record_joins_a_derived_one_under_en_us() {
    run(Some("en_US.utf8"));
}
