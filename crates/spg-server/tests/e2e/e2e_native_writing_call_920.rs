//! 9.2.0 — a SELECT that calls a function that writes runs on the native
//! protocol as on the PostgreSQL wire: its writes are made and logged, so
//! they survive a crash. The native protocol refused it with `function w
//! writes …, which is supported only when a SELECT with no FROM calls it`.

use std::time::Duration;

use crate::common;
use crate::e2e_routine_commit_920::native;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

#[test]
fn a_native_select_runs_a_function_that_writes() {
    let dir = unique_dir();
    let spawn = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .with_pgwire()
            .spawn();
        (common::ChildGuard(raw), addrs)
    };
    let (mut guard, addrs) = spawn();
    let mut n = common::connect_to(&addrs.native);
    n.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    native(&mut n, "CREATE TABLE wt (a int)").unwrap();
    native(
        &mut n,
        "CREATE FUNCTION w(x int) RETURNS int LANGUAGE sql AS 'INSERT INTO wt VALUES (x) RETURNING x'",
    )
    .unwrap();
    native(&mut n, "SELECT w(7)").unwrap();
    native(&mut n, "SELECT w(a + 1) FROM (VALUES (7)) v(a)").unwrap();
    native(&mut n, "BEGIN").unwrap();
    native(&mut n, "SELECT w(9)").unwrap();
    native(&mut n, "COMMIT").unwrap();
    let _ = guard.0.kill();
    let _ = guard.0.wait();
    let (_guard, addrs) = spawn();
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    assert_eq!(
        ok(&mut s, "SELECT string_agg(a::text, ',' ORDER BY a) FROM wt").join(""),
        "7,8,9"
    );
}
