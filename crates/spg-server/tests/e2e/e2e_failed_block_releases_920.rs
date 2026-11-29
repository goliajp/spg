//! 9.2.0 — a statement that fails inside a transaction block ends the
//! block at once, as PostgreSQL 18.6 aborts it: its work is taken back and
//! its row locks released, so another connection does not wait for the
//! client's ROLLBACK. SPG held them until then: a connection that updated
//! a row and then failed kept every other writer of that row waiting.
//! Inside a savepoint only the savepoint's work goes, and the block's
//! locks stay, as PostgreSQL keeps them. The block stays aborted on the
//! wire, its COMMIT a ROLLBACK, and recovery after a crash agrees.

use std::io::{Read, Write};
use std::net::TcpStream;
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

/// A second connection that gives up on a row lock after half a second.
fn impatient(addr: &str) -> TcpStream {
    let mut b = connect(addr);
    ok(&mut b, "SET lock_timeout = '500ms'");
    b
}

fn frame(out: &mut Vec<u8>, ty: u8, body: &[u8]) {
    out.push(ty);
    out.extend_from_slice(&u32::try_from(body.len() + 4).unwrap().to_be_bytes());
    out.extend_from_slice(body);
}

/// Parse / Bind / Execute / Sync of `sql`: whether it answered an error.
fn ext_fails(s: &mut TcpStream, sql: &str) -> bool {
    let mut p = vec![0u8];
    p.extend_from_slice(sql.as_bytes());
    p.extend_from_slice(&[0, 0, 0]);
    let mut out = Vec::new();
    frame(&mut out, b'P', &p);
    frame(&mut out, b'B', &[0, 0, 0, 0, 0, 0, 0]);
    frame(&mut out, b'E', &[0, 0, 0, 0, 0]);
    frame(&mut out, b'S', &[]);
    s.write_all(&out).unwrap();
    let mut failed = false;
    loop {
        let mut h = [0u8; 5];
        s.read_exact(&mut h).unwrap();
        let len = u32::from_be_bytes([h[1], h[2], h[3], h[4]]) as usize;
        let mut body = vec![0u8; len - 4];
        s.read_exact(&mut body).unwrap();
        failed |= h[0] == b'E';
        if h[0] == b'Z' {
            return failed;
        }
    }
}

#[test]
fn a_failed_statement_releases_its_blocks_rows() {
    let dir = unique_dir();
    let (mut guard, addrs) = spawn(&dir);
    let addr = addrs.pgwire.clone().expect("pgwire");
    let mut a = connect(&addr);
    let mut b = impatient(&addr);
    ok(&mut a, "CREATE TABLE fb (id int PRIMARY KEY, v int)");
    ok(&mut a, "CREATE TABLE nk (v int)");
    ok(
        &mut a,
        "INSERT INTO fb VALUES (1, 0), (2, 0), (3, 0), (4, 0)",
    );
    let stats = "SELECT xact_rollback FROM pg_stat_database WHERE datname = current_database()";
    let before: i64 = ok(&mut a, stats)[0].parse().unwrap();
    // a simple query
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO nk VALUES (7)");
    ok(&mut a, "UPDATE fb SET v = 1 WHERE id = 1");
    assert!(q(&mut a, "SELECT 1 / 0").is_err());
    ok(&mut b, "UPDATE fb SET v = 2 WHERE id = 1");
    let refused = q(&mut a, "SELECT 1").unwrap_err();
    assert!(refused.starts_with("25P02"), "{refused}");
    ok(&mut a, "COMMIT");
    let after: i64 = ok(&mut a, stats)[0].parse().unwrap();
    assert_eq!(after - before, 1, "one rolled-back transaction");
    // a statement of a script
    ok(&mut a, "BEGIN");
    assert!(q(&mut a, "UPDATE fb SET v = 1 WHERE id = 3; SELECT 1 / 0").is_err());
    ok(&mut b, "UPDATE fb SET v = 2 WHERE id = 3");
    ok(&mut a, "ROLLBACK");
    // the extended protocol
    ok(&mut a, "BEGIN");
    ok(&mut a, "UPDATE fb SET v = 1 WHERE id = 4");
    assert!(ext_fails(&mut a, "SELECT 1 / 0"));
    ok(&mut b, "UPDATE fb SET v = 2 WHERE id = 4");
    ok(&mut a, "ROLLBACK");
    // inside a savepoint the block's locks stay
    ok(&mut a, "BEGIN");
    ok(&mut a, "UPDATE fb SET v = 3 WHERE id = 2");
    ok(&mut a, "SAVEPOINT s");
    assert!(q(&mut a, "SELECT 1 / 0").is_err());
    let waited = q(&mut b, "UPDATE fb SET v = 4 WHERE id = 2").unwrap_err();
    assert!(waited.contains("lock timeout"), "{waited}");
    ok(&mut a, "ROLLBACK TO s");
    ok(&mut a, "COMMIT");
    let want = "1:2,2:3,3:2,4:2";
    let rows = "SELECT string_agg(id || ':' || v, ',' ORDER BY id) FROM fb";
    assert_eq!(ok(&mut a, rows).join(""), want);
    assert_eq!(ok(&mut a, "SELECT count(*) FROM nk").join(""), "0");
    // recovery replays the block as ended where it failed
    let _ = guard.0.kill();
    let _ = guard.0.wait();
    let (_guard, addrs) = spawn(&dir);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    assert_eq!(ok(&mut s, rows).join(""), want);
    assert_eq!(ok(&mut s, "SELECT count(*) FROM nk").join(""), "0");
}

#[test]
fn a_failed_native_statement_releases_its_blocks_rows() {
    let dir = unique_dir();
    let (_guard, addrs) = spawn(&dir);
    let mut b = impatient(&addrs.pgwire.clone().expect("pgwire"));
    let mut n = common::connect_to(&addrs.native);
    n.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    native(&mut n, "CREATE TABLE fb (id int PRIMARY KEY, v int)").unwrap();
    native(&mut n, "INSERT INTO fb VALUES (1, 0)").unwrap();
    native(&mut n, "BEGIN").unwrap();
    native(&mut n, "UPDATE fb SET v = 1 WHERE id = 1").unwrap();
    assert!(native(&mut n, "SELECT 1 / 0").is_err());
    ok(&mut b, "UPDATE fb SET v = 2 WHERE id = 1");
    native(&mut n, "ROLLBACK").unwrap();
    assert_eq!(ok(&mut b, "SELECT v FROM fb").join(""), "2");
}

/// A statement failing inside a savepoint takes back what came after the
/// innermost savepoint at once, its locks with it, as PostgreSQL aborts the
/// subtransaction; what came before it keeps its locks. The client's ROLLBACK
/// TO then goes on, and recovery agrees.
#[test]
fn a_failed_statement_inside_a_savepoint_releases_the_savepoints_rows() {
    let dir = unique_dir();
    let (mut guard, addrs) = spawn(&dir);
    let addr = addrs.pgwire.clone().expect("pgwire");
    let mut a = connect(&addr);
    let mut b = impatient(&addr);
    ok(&mut a, "CREATE TABLE sp (id int PRIMARY KEY, v int)");
    ok(
        &mut a,
        "INSERT INTO sp VALUES (1, 0), (2, 0), (3, 0), (4, 0)",
    );
    ok(&mut a, "BEGIN");
    ok(&mut a, "UPDATE sp SET v = 1 WHERE id = 1");
    ok(&mut a, "SAVEPOINT s1");
    ok(&mut a, "UPDATE sp SET v = 1 WHERE id = 2");
    ok(&mut a, "SAVEPOINT s2");
    ok(&mut a, "UPDATE sp SET v = 1 WHERE id = 3");
    assert!(q(&mut a, "SELECT 1 / 0").is_err());
    // the failed one again: nothing more is taken back
    assert!(q(&mut a, "SELECT 1").unwrap_err().starts_with("25P02"));
    ok(&mut b, "UPDATE sp SET v = 2 WHERE id = 3");
    for id in [1, 2] {
        let waited = q(&mut b, &format!("UPDATE sp SET v = 2 WHERE id = {id}"));
        assert!(
            waited.as_ref().is_err_and(|e| e.contains("lock timeout")),
            "{id}: {waited:?}"
        );
    }
    ok(&mut a, "ROLLBACK TO s2");
    ok(&mut a, "UPDATE sp SET v = 1 WHERE id = 4");
    ok(&mut a, "COMMIT");
    let rows = "SELECT string_agg(id || ':' || v, ',' ORDER BY id) FROM sp";
    let want = "1:1,2:1,3:2,4:1";
    assert_eq!(ok(&mut a, rows).join(""), want);
    let _ = guard.0.kill();
    let _ = guard.0.wait();
    let (_guard, addrs) = spawn(&dir);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    assert_eq!(ok(&mut s, rows).join(""), want);
}
