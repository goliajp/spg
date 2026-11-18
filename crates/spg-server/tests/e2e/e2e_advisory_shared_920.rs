//! Advisory locks in shared mode, and waits for them in the wait-for
//! graph. Any number of sessions share a key, one holds it exclusively,
//! and a session's own holds never conflict; `pg_locks` lists a row per
//! mode. Two sessions each waiting for a key the other holds is a
//! deadlock, and the one that has waited longest gives up with 40P01.
//! Expected values are PostgreSQL 18.6's.

use std::sync::mpsc;
use std::time::Duration;

use crate::e2e_drop_column_920::{err, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_shared_key_admits_sharers_and_keeps_an_exclusive_out() {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let mut b = reconnect(&dir);
    ok(&mut a, "SELECT pg_advisory_lock_shared(7)");
    assert_eq!(
        ok(
            &mut b,
            "SELECT pg_try_advisory_lock_shared(7), pg_try_advisory_lock(7), \
             pg_try_advisory_xact_lock_shared(7)"
        ),
        ["t|f|t"]
    );
    assert_eq!(ok(&mut a, "SELECT pg_try_advisory_lock(7)"), ["f"]);
    assert_eq!(
        ok(
            &mut b,
            "SELECT mode, count(*) FROM pg_locks WHERE locktype = 'advisory' AND objid = 7 \
             GROUP BY mode ORDER BY mode"
        ),
        ["ShareLock|2"]
    );
    assert_eq!(
        ok(
            &mut b,
            "SELECT pg_advisory_unlock_shared(7), pg_advisory_unlock_shared(7), \
             pg_advisory_unlock(7)"
        ),
        ["t|f|f"]
    );
    // its own shared hold does not keep a session from the exclusive one
    assert_eq!(
        ok(
            &mut a,
            "SELECT pg_try_advisory_lock(7), pg_advisory_unlock_shared(7)"
        ),
        ["t|t"]
    );
    assert_eq!(
        ok(
            &mut b,
            "SELECT pg_try_advisory_lock_shared(7), pg_try_advisory_lock(7)"
        ),
        ["f|f"]
    );
    // a blocking shared request beside a shared hold does not wait
    ok(&mut a, "SELECT pg_advisory_unlock(7)");
    ok(&mut a, "SELECT pg_advisory_lock_shared(5)");
    assert_eq!(ok(&mut b, "SELECT pg_advisory_lock_shared(5)"), [""]);
    ok(&mut b, "SET lock_timeout = '300ms'");
    assert_eq!(
        err(&mut b, "SELECT pg_advisory_lock(5)"),
        "55P03 canceling statement due to lock timeout"
    );
}

#[test]
fn two_sessions_waiting_on_each_other_is_a_deadlock() {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let mut b = reconnect(&dir);
    ok(&mut a, "SELECT pg_advisory_lock(1)");
    ok(&mut b, "SELECT pg_advisory_lock(2)");
    let (tx_a, rx_a) = mpsc::channel();
    let ta = std::thread::spawn(move || {
        tx_a.send(crate::e2e_table_locks_920::q(
            &mut a,
            "SELECT pg_advisory_lock(2)",
        ))
        .unwrap();
        a
    });
    assert!(rx_a.recv_timeout(Duration::from_millis(400)).is_err());
    let (tx_b, rx_b) = mpsc::channel();
    let tb = std::thread::spawn(move || {
        tx_b.send(crate::e2e_table_locks_920::q(
            &mut b,
            "SELECT pg_advisory_lock(1)",
        ))
        .unwrap();
        b
    });
    // the first to wait is the one that gives up
    let a_got = rx_a.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(a_got, Err(String::from("40P01 deadlock detected")));
    let mut a = ta.join().unwrap();
    assert!(rx_b.recv_timeout(Duration::from_millis(300)).is_err());
    ok(&mut a, "SELECT pg_advisory_unlock_all()");
    assert_eq!(
        rx_b.recv_timeout(Duration::from_secs(10)).unwrap(),
        Ok(vec![String::new()])
    );
    tb.join().unwrap();
}
