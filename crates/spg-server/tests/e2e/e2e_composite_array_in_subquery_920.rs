//! 9.2.0 — an uncorrelated `IN (SELECT …)` over a column holding an array
//! of a composite type failed with `operator does not exist: record[] =
//! text[]` as soon as the subquery returned an empty array: `{}` was
//! handed back without its type and read as `text[]`. PostgreSQL 18.6
//! answers. Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

const SETUP: [&str; 6] = [
    "create type cp as (x int, y text)",
    "create table ja(id int, r cp[])",
    "insert into ja values (1, array[row(1,'a')::cp]), (2, array[row(1,'a')::cp]), \
     (3, array[row(2,'b')::cp, row(3,'c')::cp]), (4, null), (5, array[row(null,'a')::cp]), \
     (6, '{}')",
    "create type cnum as (n numeric, t text)",
    "create table jan(id int, r cnum[])",
    "insert into jan values (1, array[row(1.0,'a')::cnum]), (2, array[row(1.00,'a')::cnum]), \
     (3, array[row(2,'b')::cnum])",
];

const CASES: [(&str, &str); 12] = [
    (
        "select count(*) from ja x where x.r in (select r from ja)",
        "5",
    ),
    (
        "select count(*) from ja x where x.r not in (select r from ja where r is not null)",
        "0",
    ),
    (
        "select count(*) from ja x where x.r = any (select r from ja)",
        "5",
    ),
    (
        "select id from ja x where x.r in (select r from ja where id = 6)",
        "6",
    ),
    (
        "select count(*) from ja x where x.r in \
         (select r from ja where id = 6 union all select r from ja where id = 1)",
        "3",
    ),
    (
        "select id from ja x where x.r in (select r from ja where id = 3)",
        "3",
    ),
    (
        "select count(*) from ja x where exists (select 1 from ja y where y.r = x.r)",
        "5",
    ),
    (
        "select count(*) from ja x where x.r in (select array[row(1,'a')::cp])",
        "2",
    ),
    (
        "select count(*) from jan x where x.r in (select r from jan)",
        "3",
    ),
    (
        "select count(*) from jan x where x.r in (select r from jan where id = 2)",
        "2",
    ),
    (
        "select count(*) from jan x where x.r not in (select r from jan where id = 2)",
        "1",
    ),
    (
        "select count(*) from ja x where x.r = (select r from ja where id = 6)",
        "1",
    ),
];

#[test]
fn an_empty_record_array_from_a_subquery_keeps_its_type() {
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
