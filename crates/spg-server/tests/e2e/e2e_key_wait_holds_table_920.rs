//! 9.2.0 — a statement waiting for another transaction's key holds its
//! table lock while it waits.
//!
//! An `INSERT` outside a transaction that met a key another transaction
//! had inserted waited for it holding no lock on the table, so that
//! transaction's `ALTER TABLE` went ahead and the `INSERT` then waited for
//! it for good. On PostgreSQL 18.6 the `INSERT` holds `RowExclusiveLock`,
//! the two wait for each other, and the `INSERT` fails with a deadlock.

use std::time::Duration;

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, q, spawn, unique_dir};

#[test]
fn a_key_waiter_holds_its_table_against_ddl() {
    key_waiter_against_ddl(false);
}

/// The same while another table is locked strongly elsewhere, which sends
/// the statement down the path that takes its locks and lets them go.
#[test]
fn a_key_waiter_holds_its_table_against_ddl_beside_a_strong_lock() {
    key_waiter_against_ddl(true);
}

fn key_waiter_against_ddl(strong_elsewhere: bool) {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut a = connect(&addr);
    ok(&mut a, "CREATE TABLE ht (id int PRIMARY KEY, v int)");
    ok(&mut a, "CREATE TABLE other (x int)");
    let mut d = connect(&addr);
    if strong_elsewhere {
        ok(&mut d, "BEGIN");
        ok(&mut d, "LOCK TABLE other IN ACCESS EXCLUSIVE MODE");
    }
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO ht VALUES (5, 1)");
    let mut b = connect(&addr);
    let pid = ok(&mut b, "SELECT pg_backend_pid()").remove(0);
    let waiter = std::thread::spawn(move || q(&mut b, "INSERT INTO ht VALUES (5, 2)"));
    let mut c = connect(&addr);
    let asks = format!("SELECT wait_event_type FROM pg_stat_activity WHERE pid = {pid}");
    assert!(common::wait_until(Duration::from_secs(10), || {
        q(&mut c, &asks).is_ok_and(|r| r == ["Lock"])
    }));
    ok(&mut a, "ALTER TABLE ht ADD COLUMN w int");
    assert_eq!(
        waiter.join().unwrap(),
        Err("40P01 deadlock detected".to_string())
    );
    ok(&mut a, "COMMIT");
    assert_eq!(ok(&mut c, "SELECT count(*) FROM ht"), ["1"]);
}
