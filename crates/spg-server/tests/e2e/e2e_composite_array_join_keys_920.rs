//! 9.2.0 — a hash join whose key is an array of a composite type met a
//! table's stored array (the text of each record) on one side and a
//! derived table's array of records on the other, and no row joined:
//! `ja x join (select distinct r from ja) y on x.r = y.r` answered 0 where
//! PostgreSQL 18.6 answers 5. Expected values are PostgreSQL 18.6's.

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
        "select count(*) from ja x join (select distinct r from ja) y on x.r = y.r",
        "5",
    ),
    (
        "select count(*) from (select distinct r from ja) y join ja x on y.r = x.r",
        "5",
    ),
    (
        "select count(*) from ja x join (select r from ja) y on x.r = y.r",
        "7",
    ),
    ("select count(*) from ja x join ja y on x.r = y.r", "7"),
    (
        "select count(*) from ja x join (select array[row(1,'a')::cp] r) y on x.r = y.r",
        "2",
    ),
    (
        "select count(*) from ja x join (values (array[(2,'b')::cp, (3,'c')::cp]), \
         (array[(3,'c')::cp, (2,'b')::cp])) y(r) on x.r = y.r",
        "1",
    ),
    (
        "select count(*) from ja x join (select distinct r from ja) y using (r)",
        "5",
    ),
    (
        "select count(*) from ja x left join (select distinct r from ja) y on x.r = y.r \
         where y.r is null",
        "1",
    ),
    (
        "select string_agg(x.id || ':' || y.id, ',' order by x.id, y.id) \
         from ja x join (select id, r from ja) y on x.r = y.r",
        "1:1,1:2,2:1,2:2,3:3,5:5,6:6",
    ),
    ("select count(*) from jan x join jan y on x.r = y.r", "5"),
    (
        "select count(*) from jan x join (select distinct r from jan) y on x.r = y.r",
        "3",
    ),
    (
        "select count(*) from jan x join (select r from jan) y on x.r = y.r",
        "5",
    ),
];

#[test]
fn a_stored_record_array_joins_a_derived_one() {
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
