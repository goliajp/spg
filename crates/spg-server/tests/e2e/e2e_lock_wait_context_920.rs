//! 9.2.0 — a row-lock wait that fails says which row it waited for, as
//! PostgreSQL 18.6's CONTEXT does: `while updating tuple (0,2) in relation
//! "fb"`, `deleting` for a DELETE, `locking` for SELECT … FOR UPDATE, after
//! a lock timeout and after a deadlock alike. SPG sent no CONTEXT.

use std::time::Duration;

use crate::e2e_conn_control_round318::{field_of, open, read_until_ready, send_query, spawn};

fn run(s: &mut std::net::TcpStream, sql: &str) -> Vec<crate::e2e_conn_control_round318::PgMessage> {
    send_query(s, sql);
    read_until_ready(s)
}

fn context(msgs: &[crate::e2e_conn_control_round318::PgMessage]) -> Option<String> {
    msgs.iter()
        .find(|m| m.ty == b'E')
        .and_then(|e| field_of(e, b'W'))
}

#[test]
fn a_failed_row_wait_names_its_row() {
    let (_guard, addr) = spawn();
    let mut a = open(&addr, "a");
    let mut b = open(&addr, "b");
    for s in [&mut a, &mut b] {
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    }
    run(&mut a, "CREATE TABLE fb (id int PRIMARY KEY, v int)");
    run(&mut a, "INSERT INTO fb VALUES (1, 0), (2, 0)");
    run(&mut a, "BEGIN");
    run(&mut a, "UPDATE fb SET v = 1 WHERE id = 2");
    run(&mut b, "SET lock_timeout = '200ms'");
    for (sql, verb) in [
        ("UPDATE fb SET v = 2 WHERE id = 2", "updating"),
        ("DELETE FROM fb WHERE id = 2", "deleting"),
        ("SELECT * FROM fb WHERE id = 2 FOR UPDATE", "locking"),
    ] {
        let msgs = run(&mut b, sql);
        assert_eq!(
            context(&msgs).as_deref(),
            Some(format!("while {verb} tuple (0,2) in relation \"fb\"").as_str()),
            "{sql}"
        );
    }
    run(&mut a, "ROLLBACK");
    // a deadlock: a holds row 1 and waits for row 2, which b holds
    run(&mut b, "SET lock_timeout = 0");
    run(&mut b, "SET deadlock_timeout = '100ms'");
    run(&mut a, "BEGIN");
    run(&mut b, "BEGIN");
    run(&mut a, "UPDATE fb SET v = 1 WHERE id = 1");
    run(&mut b, "UPDATE fb SET v = 2 WHERE id = 2");
    // a waits as a locking read, b as a write: whichever loses names its own verb
    send_query(&mut a, "SELECT * FROM fb WHERE id = 2 FOR UPDATE");
    std::thread::sleep(Duration::from_millis(300));
    let msgs_b = run(&mut b, "UPDATE fb SET v = 2 WHERE id = 1");
    let msgs_a = read_until_ready(&mut a);
    let lost = |msgs: &[crate::e2e_conn_control_round318::PgMessage], verb: &str| {
        msgs.iter().find(|m| m.ty == b'E').map(|e| {
            assert_eq!(field_of(e, b'C').as_deref(), Some("40P01"));
            let ctx = field_of(e, b'W').expect("the deadlock names its row");
            assert!(
                ctx.starts_with(&format!("while {verb} tuple (0,"))
                    && ctx.ends_with(" in relation \"fb\""),
                "{ctx}"
            );
        })
    };
    let a_lost = lost(&msgs_a, "locking").is_some();
    let b_lost = lost(&msgs_b, "updating").is_some();
    assert!(a_lost != b_lost, "exactly one side loses the deadlock");
}
