//! 9.2.0 — `array_agg` over only NULLs built a text array, so
//! `pg_typeof(array_agg(a))` over an int column holding NULL said `text[]`,
//! `|| 5::bigint` failed and comparing with `array[null::int]` found no
//! operator. PostgreSQL 18.6 keeps the argument's type: `integer[]`,
//! `bigint[]`, `date[]`, `numeric[]`. Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

const SETUP: [&str; 4] = [
    "create table an(a int)",
    "insert into an values (null)",
    "create table anb(b bigint, d date, n numeric, t text, f float8, bo bool)",
    "insert into anb values (null,null,null,null,null,null),(null,null,null,null,null,null)",
];

const CASES: [(&str, &str); 11] = [
    ("select pg_typeof(array_agg(a)) from an", "integer[]"),
    ("select array_agg(a) from an", "{NULL}"),
    (
        "select pg_typeof(array_agg(a)) from an where false",
        "integer[]",
    ),
    (
        "select pg_typeof(array_agg(b)), pg_typeof(array_agg(d)), pg_typeof(array_agg(n)), \
         pg_typeof(array_agg(t)), pg_typeof(array_agg(f)), pg_typeof(array_agg(bo)) from anb",
        "bigint[]|date[]|numeric[]|text[]|double precision[]|boolean[]",
    ),
    (
        "select array_agg(b), array_agg(d), array_agg(n) from anb",
        "{NULL,NULL}|{NULL,NULL}|{NULL,NULL}",
    ),
    ("select array_agg(b) || 5::bigint from anb", "{NULL,NULL,5}"),
    ("select array_agg(a) = array[null::int] from an", "t"),
    (
        "select pg_typeof(array_agg(distinct a)) from an",
        "integer[]",
    ),
    (
        "select pg_typeof(array_agg(a order by a)) from an",
        "integer[]",
    ),
    ("select pg_typeof((array_agg(a))[1]) from an", "integer"),
    (
        "select pg_typeof(array_agg(b)) from anb group by d",
        "bigint[]",
    ),
];

#[test]
fn an_all_null_array_agg_keeps_its_element_type() {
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
