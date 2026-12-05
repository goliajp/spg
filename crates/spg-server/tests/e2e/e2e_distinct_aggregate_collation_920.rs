//! 9.2.0 — a DISTINCT collection aggregate with no ORDER BY of its own
//! emits its values in the order its dedup sort leaves them, and
//! PostgreSQL 18.6 sorts text there by the argument's collation: on an
//! `en_US.utf8` database `string_agg(distinct t, ',')` is `a,A,...,_x,-y`,
//! where byte order gave `-y,A,B,_x,a,...`. A `C` column, or an explicit
//! `COLLATE "C"`, keeps byte order. Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

const SETUP: [&str; 5] = [
    "create type cnum as (n numeric, s text)",
    "create table d(id int, r cnum)",
    "insert into d values (1, row(1.0,'a')), (2, row(1.00,'a')), (3, row(2,'b'))",
    "create table w(t text, tc text collate \"C\")",
    "insert into w values ('b','b'),('B','B'),('a','a'),('A','A'),('_x','_x'),('-y','-y'), \
     ('a b','a b'),('ab','ab'),('a','a')",
];

const CASES: [(&str, &str); 10] = [
    (
        "select string_agg(distinct r::text, ',') from d",
        "(1.00,a),(1.0,a),(2,b)",
    ),
    (
        "select array_agg(distinct r::text) from d",
        "{\"(1.00,a)\",\"(1.0,a)\",\"(2,b)\"}",
    ),
    (
        "select string_agg(distinct t, ',') from w",
        "a,A,a b,ab,b,B,_x,-y",
    ),
    (
        "select array_agg(distinct t) from w",
        "{a,A,\"a b\",ab,b,B,_x,-y}",
    ),
    (
        "select string_agg(distinct tc, ',') from w",
        "-y,A,B,_x,a,a b,ab,b",
    ),
    (
        "select string_agg(distinct t collate \"C\", ',') from w",
        "-y,A,B,_x,a,a b,ab,b",
    ),
    (
        "select string_agg(distinct tc collate \"en_US\", ',') from w",
        "a,A,a b,ab,b,B,_x,-y",
    ),
    (
        "select length(t), string_agg(distinct t, ',') from w group by length(t) order by 1",
        "1|a,A,b,B,2|ab,_x,-y,3|a b",
    ),
    (
        "select string_agg(distinct v, ',') from (values ('b'),('B'),('a'),('_x')) s(v)",
        "a,b,B,_x",
    ),
    (
        "select string_agg(distinct t, ',' order by t) from w",
        "a,A,a b,ab,b,B,_x,-y",
    ),
];

#[test]
fn a_distinct_aggregate_sorts_text_by_its_collation() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env("SPG_LC_COLLATE", "en_US.utf8")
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
