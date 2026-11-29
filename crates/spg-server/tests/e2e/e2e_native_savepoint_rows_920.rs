//! 9.2.0 — a native-protocol savepoint takes back its own rows and their
//! locks, as PostgreSQL 18.6's does: by the client's ROLLBACK TO, and at
//! once when a statement fails inside it; what came before keeps its
//! locks. A native block wrote a copy of the database under one writer
//! version, so a ROLLBACK TO undid its rows but no lock went with them.

use std::time::Duration;

use crate::common;
use crate::e2e_routine_commit_920::native;
use crate::e2e_table_locks_920::{connect, ok, q, unique_dir};

fn spawn(dir: &std::path::Path) -> (common::ChildGuard, common::ServerAddrs) {
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    (common::ChildGuard(raw), addrs)
}

#[test]
fn a_native_savepoint_takes_back_its_rows_locks() {
    let dir = unique_dir();
    let (mut guard, addrs) = spawn(&dir);
    let mut b = connect(&addrs.pgwire.clone().expect("pgwire"));
    ok(&mut b, "SET lock_timeout = '300ms'");
    let mut n = common::connect_to(&addrs.native);
    n.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    native(&mut n, "CREATE TABLE sp (id int PRIMARY KEY, v int)").unwrap();
    native(&mut n, "INSERT INTO sp VALUES (1, 0), (2, 0), (3, 0)").unwrap();
    native(&mut n, "BEGIN").unwrap();
    native(&mut n, "UPDATE sp SET v = 1 WHERE id = 1").unwrap();
    // the client's ROLLBACK TO
    native(&mut n, "SAVEPOINT s").unwrap();
    native(&mut n, "UPDATE sp SET v = 1 WHERE id = 2").unwrap();
    native(&mut n, "ROLLBACK TO s").unwrap();
    ok(&mut b, "UPDATE sp SET v = 2 WHERE id = 2");
    // a statement failing inside it
    native(&mut n, "UPDATE sp SET v = 1 WHERE id = 3").unwrap();
    assert!(native(&mut n, "SELECT 1 / 0").is_err());
    ok(&mut b, "UPDATE sp SET v = 2 WHERE id = 3");
    // what came before the savepoint keeps its lock
    let waited = q(&mut b, "UPDATE sp SET v = 2 WHERE id = 1");
    assert!(
        waited.as_ref().is_err_and(|e| e.contains("lock timeout")),
        "{waited:?}"
    );
    native(&mut n, "ROLLBACK TO s").unwrap();
    native(&mut n, "COMMIT").unwrap();
    let rows = "SELECT string_agg(id || ':' || v, ',' ORDER BY id) FROM sp";
    let want = "1:1,2:2,3:2";
    assert_eq!(ok(&mut b, rows).join(""), want);
    drop(b);
    let _ = guard.0.kill();
    let _ = guard.0.wait();
    let (_guard, addrs) = spawn(&dir);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    assert_eq!(ok(&mut s, rows).join(""), want);
}
