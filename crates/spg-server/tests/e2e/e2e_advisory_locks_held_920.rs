//! 9.2.0 — advisory locks are held wherever they are taken, and keep
//! another session out, as on PostgreSQL 18.6.
//!
//! Only a call at the top of a statement with a literal key took a lock.
//! One inside a function, or keyed by a column or a parameter, took
//! nothing while `pg_try_advisory_lock` answered true, so a job queue
//! that claims rows by their id excluded no one; a blocking call on a key
//! another session held went ahead without waiting; a transaction-level
//! lock outlived its transaction; and `pg_locks` listed none. Expected
//! values are PostgreSQL 18.6's for the same statements.

use std::net::TcpStream;
use std::sync::mpsc;
use std::time::Duration;

use crate::e2e_drop_column_920::{reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_advisory_lock_is_held_wherever_it_is_taken() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION boom() RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN PERFORM pg_advisory_lock(42); RAISE EXCEPTION 'boom'; END $$",
        "CREATE FUNCTION calm(k bigint) RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN PERFORM pg_advisory_lock(k); RETURN 1; END $$",
        "CREATE TABLE kt (k bigint)",
        "INSERT INTO kt VALUES (45)",
    ] {
        ok(&mut s, sql);
    }
    // a session-level lock outlives the statement that failed after it
    assert!(crate::e2e_table_locks_920::q(&mut s, "SELECT boom()").is_err());
    for (sql, want) in [
        ("SELECT pg_advisory_unlock(42)", "t"),
        ("SELECT calm(44)", "1"),
        ("SELECT pg_advisory_unlock(44)", "t"),
        ("SELECT pg_try_advisory_lock(k) FROM kt", "t"),
        ("SELECT pg_advisory_unlock(45)", "t"),
        ("SELECT pg_advisory_unlock(45)", "f"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    // a transaction-level lock ends with its transaction
    for sql in ["BEGIN", "SELECT pg_advisory_xact_lock(9)", "COMMIT"] {
        ok(&mut s, sql);
    }
    assert_eq!(ok(&mut s, "SELECT pg_advisory_unlock(9)"), ["f"]);
    // pg_locks lists them, the key split into classid and objid
    for sql in [
        "SELECT pg_advisory_lock(12)",
        "SELECT pg_advisory_lock(1, 2)",
        "SELECT pg_advisory_lock(5000000000)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT locktype, classid, objid, objsubid, pid = pg_backend_pid(), mode, granted \
             FROM pg_locks WHERE locktype = 'advisory' ORDER BY objsubid, classid, objid"
        ),
        [
            "advisory|0|12|1|t|ExclusiveLock|t",
            "advisory|1|705032704|1|t|ExclusiveLock|t",
            "advisory|1|2|2|t|ExclusiveLock|t",
        ]
    );
    // a later statement that is run again keeps what earlier ones took
    ok(&mut s, "SELECT pg_advisory_lock(80)");
    assert!(crate::e2e_table_locks_920::q(&mut s, "SELECT nosuchfn()").is_err());
    assert_eq!(ok(&mut s, "SELECT pg_advisory_unlock(80)"), ["t"]);
    ok(&mut s, "SELECT pg_advisory_unlock_all()");
    assert_eq!(
        ok(
            &mut s,
            "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory'"
        ),
        ["0"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// `waiter`'s statement does not finish while `a` holds `key`, and does
/// once `a` lets it go, answering `want`.
fn waits_for(
    a: &mut TcpStream,
    mut waiter: TcpStream,
    sql: &'static str,
    key: i64,
    want: &str,
) -> TcpStream {
    let (tx, rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let got = ok(&mut waiter, sql);
        tx.send(got).unwrap();
        waiter
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(500)).is_err(),
        "{sql} did not wait"
    );
    assert_eq!(ok(a, &format!("SELECT pg_advisory_unlock({key})")), ["t"]);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(10)).unwrap(),
        [want],
        "{sql}"
    );
    handle.join().unwrap()
}

#[test]
fn a_held_advisory_lock_keeps_another_session_out() {
    let dir = unique_dir();
    let (mut child, mut a) = start(&dir);
    ok(&mut a, "CREATE TABLE kt (k bigint)");
    ok(&mut a, "INSERT INTO kt VALUES (77)");
    ok(&mut a, "SELECT pg_advisory_lock(77)");
    let mut b = reconnect(&dir);
    assert_eq!(ok(&mut b, "SELECT pg_try_advisory_lock(k) FROM kt"), ["f"]);
    assert_eq!(ok(&mut b, "SELECT pg_try_advisory_lock(77)"), ["f"]);
    // the blocking form waits until the holder lets go, in a function too,
    // and an EXCEPTION clause there does not take the wait for an error
    let mut b = waits_for(&mut a, b, "SELECT pg_advisory_lock(77)", 77, "");
    assert_eq!(ok(&mut a, "SELECT pg_try_advisory_lock(77)"), ["f"]);
    assert_eq!(ok(&mut b, "SELECT pg_advisory_unlock(77)"), ["t"]);
    for sql in [
        "CREATE FUNCTION calm(k bigint) RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN PERFORM pg_advisory_lock(k); RETURN 1; END $$",
        "CREATE FUNCTION guarded(k bigint) RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN PERFORM pg_advisory_lock(k); RETURN 1; \
         EXCEPTION WHEN OTHERS THEN RETURN -1; END $$",
        "CREATE FUNCTION by_query() RETURNS int LANGUAGE sql AS \
         $$ SELECT 1 FROM kt WHERE pg_advisory_lock(k)::text = '' $$",
        "SELECT pg_advisory_lock(78)",
        "SELECT pg_advisory_lock(79)",
    ] {
        ok(&mut a, sql);
    }
    let b = waits_for(&mut a, b, "SELECT calm(78)", 78, "1");
    let mut b = waits_for(&mut a, b, "SELECT guarded(79)", 79, "1");
    assert_eq!(
        ok(
            &mut b,
            "SELECT pg_advisory_unlock(78), pg_advisory_unlock(79)"
        ),
        ["t|t"]
    );
    // a lock a query of the body asks for
    ok(&mut a, "SELECT pg_advisory_lock(77)");
    let mut b = waits_for(&mut a, b, "SELECT by_query()", 77, "1");
    assert_eq!(ok(&mut b, "SELECT pg_advisory_unlock(77)"), ["t"]);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn advisory_xact_lock_released_after_read() {
    let dir = unique_dir();
    let (child, mut writer) = start(&dir);
    let child = crate::common::ChildGuard(child);
    let mut reader = reconnect(&dir);
    ok(
        &mut writer,
        "CREATE FUNCTION xl() RETURNS int LANGUAGE sql AS
         'SELECT pg_advisory_xact_lock(778901); SELECT 1'",
    );
    let locks = "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND objid = 778901";
    let obtain = "SELECT pg_try_advisory_xact_lock(778901)";
    assert_eq!(ok(&mut writer, "SELECT xl()"), ["1"]);
    assert_eq!(ok(&mut reader, locks), ["0"]);
    assert_eq!(ok(&mut reader, obtain), ["t"]);

    ok(&mut writer, "BEGIN");
    assert_eq!(ok(&mut writer, "SELECT xl()"), ["1"]);
    assert_eq!(ok(&mut reader, locks), ["1"]);
    assert_eq!(ok(&mut reader, obtain), ["f"]);
    ok(&mut writer, "ROLLBACK");
    assert_eq!(ok(&mut reader, locks), ["0"]);
    assert_eq!(ok(&mut reader, obtain), ["t"]);
    drop(reader);
    drop(writer);
    drop(child);
    std::fs::remove_dir_all(dir).unwrap();
}
