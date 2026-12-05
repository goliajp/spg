//! 9.2.0 — an `oid[]` holds its elements as bigints, so `unnest` typed
//! the column it gives `bigint`: `pg_typeof(x) from unnest('{1}'::oid[]) x`
//! answered `bigint` where PostgreSQL 18.6 answers `oid`, in FROM, with
//! ORDINALITY, as a select-list call and beside another array. Expected
//! values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

const CASES: [(&str, &str); 8] = [
    ("select pg_typeof(x) from unnest('{1}'::oid[]) x", "oid"),
    ("select x from unnest('{1,23}'::oid[]) x", "1,23"),
    (
        "select pg_typeof(x) from unnest(array[1::oid, 2::oid]) x",
        "oid,oid",
    ),
    (
        "select pg_typeof(x), n from unnest('{7,8}'::oid[]) with ordinality t(x, n)",
        "oid|1,oid|2",
    ),
    ("select pg_typeof(unnest('{1}'::oid[]))", "oid"),
    (
        "select pg_typeof(x), pg_typeof(y) from unnest('{1}'::oid[], '{2}'::int[]) t(x, y)",
        "oid|integer",
    ),
    ("select x = 23 from unnest('{1,23}'::oid[]) x", "f,t"),
    (
        "select pg_typeof(x) from unnest('{1}'::bigint[]) x",
        "bigint",
    ),
];

#[test]
fn unnest_of_an_oid_array_gives_oids() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    ok(&mut s, "create table toid(o oid[])");
    ok(&mut s, "insert into toid values ('{5,6}')");
    assert_eq!(
        ok(&mut s, "select pg_typeof(x) from toid, unnest(o) x").join(","),
        "oid,oid"
    );
    for (sql, want) in CASES {
        assert_eq!(ok(&mut s, sql).join(","), want, "{sql}");
    }
}
