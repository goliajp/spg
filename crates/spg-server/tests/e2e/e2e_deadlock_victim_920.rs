//! 9.2.0 — a deadlock aborts the transaction that began to wait first, as
//! PostgreSQL 18.6's does (its first waiter's `deadlock_timeout` runs out
//! first and it aborts itself), once it has waited that long, and the
//! other goes on then. SPG aborted the one with the latest writer version,
//! which a statement's retries made either side from one run to the next,
//! and at once.

use std::net::TcpStream;
use std::time::{Duration, Instant};

use crate::e2e_error_position_900::{field, open, read_until_ready, run, send_msg};

fn send(s: &mut TcpStream, sql: &str) {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    send_msg(s, b'Q', &b);
}

/// [`send`] over the extended protocol: Parse / Bind / Execute / Sync.
fn send_extended(s: &mut TcpStream, sql: &str) {
    let mut p = vec![0u8];
    p.extend_from_slice(sql.as_bytes());
    p.extend_from_slice(&[0, 0, 0]);
    send_msg(s, b'P', &p);
    send_msg(s, b'B', &[0, 0, 0, 0, 0, 0, 0]);
    send_msg(s, b'E', &[0, 0, 0, 0, 0]);
    send_msg(s, b'S', &[]);
}

/// The SQLSTATE a statement sent with [`send`] failed with, if it failed.
fn outcome(s: &mut TcpStream) -> Option<String> {
    let msgs = read_until_ready(s);
    msgs.iter()
        .find(|m| m.ty == b'E')
        .and_then(|e| field(&e.body, b'C'))
}

#[test]
fn a_deadlock_aborts_the_transaction_that_waited_first() {
    let dir = crate::common::tmp_base().join(format!("spg-e2e-dlv-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = crate::common::ChildGuard(raw);
    let addr = addrs.pgwire.clone().unwrap();
    let mut setup = open(&addr);
    run(&mut setup, "CREATE TABLE dl (id int PRIMARY KEY, v int)");
    // the third time the first waiter's statement locks a free row before
    // the one it waits for, on each of its tries; then with a
    // `deadlock_timeout` of its own; the last time the first waiter's
    // statement comes over the extended protocol
    for (a_first, a_waits, timeout_ms, extended) in [
        (true, "UPDATE dl SET v = 1 WHERE id = 2", 1000, false),
        (false, "UPDATE dl SET v = 1 WHERE id = 2", 1000, false),
        (true, "UPDATE dl SET v = 1 WHERE id IN (3, 2)", 1000, false),
        (true, "UPDATE dl SET v = 1 WHERE id = 2", 300, false),
        (true, "UPDATE dl SET v = 1 WHERE id = 2", 1000, true),
    ] {
        run(&mut setup, "DELETE FROM dl");
        run(&mut setup, "INSERT INTO dl VALUES (3, 0), (1, 0), (2, 0)");
        let (mut a, mut b) = (open(&addr), open(&addr));
        if timeout_ms != 1000 {
            for s in [&mut a, &mut b] {
                run(s, &format!("SET deadlock_timeout = '{timeout_ms}ms'"));
            }
        }
        run(&mut a, "BEGIN");
        run(&mut a, "UPDATE dl SET v = 1 WHERE id = 1");
        run(&mut b, "BEGIN");
        run(&mut b, "UPDATE dl SET v = 2 WHERE id = 2");
        let (first, second, first_sql, second_sql) = if a_first {
            (&mut a, &mut b, a_waits, "UPDATE dl SET v = 2 WHERE id = 1")
        } else {
            (&mut b, &mut a, "UPDATE dl SET v = 2 WHERE id = 1", a_waits)
        };
        let began = Instant::now();
        if extended {
            send_extended(first, first_sql);
        } else {
            send(first, first_sql);
        }
        std::thread::sleep(Duration::from_millis(100));
        send(second, second_sql);
        assert_eq!(
            outcome(first).as_deref(),
            Some("40P01"),
            "a_first {a_first}"
        );
        let waited = began.elapsed();
        assert!(
            waited >= Duration::from_millis(timeout_ms * 9 / 10)
                && waited < Duration::from_millis(timeout_ms + 500),
            "reported after {waited:?}, deadlock_timeout {timeout_ms} ms"
        );
        assert_eq!(outcome(second), None, "a_first {a_first}");
        run(first, "ROLLBACK");
        run(second, "COMMIT");
        let want = if a_first {
            "1:2,2:2,3:0"
        } else {
            "1:1,2:1,3:0"
        };
        send(
            &mut setup,
            "SELECT string_agg(id || ':' || v, ',' ORDER BY id) FROM dl",
        );
        let rows = read_until_ready(&mut setup);
        let d = rows.iter().find(|m| m.ty == b'D').unwrap();
        assert_eq!(
            String::from_utf8_lossy(&d.body[6..]),
            want,
            "a_first {a_first}"
        );
    }
}
