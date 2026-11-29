//! 9.2.0 — a PL/pgSQL loop runs as long as it needs, and stops when its
//! client asks, as in PostgreSQL 18.6: a CancelRequest ends it with 57014
//! `canceling statement due to user request`. SPG stopped every LOOP,
//! WHILE and FOR at a million iterations, because nothing but a timeout
//! could reach a running loop.

use std::net::TcpStream;
use std::time::Duration;

use crate::common::ChildGuard;
use crate::e2e_conn_control_round318::{field_of, open, read_until_ready, spawn};
use crate::e2e_query_cancel::{
    handshake, local_spawn, read_message, send_cancel, send_query, send_startup, unique_tmpdir,
};

/// The NOTICE a DO block raises once its loop has run past a million.
fn noticed(body: &str) -> Option<String> {
    let (_guard, addr) = spawn();
    let mut s = open(&addr, "alice");
    // a million iterations take a while in a debug build
    s.set_read_timeout(Some(Duration::from_secs(600))).unwrap();
    crate::e2e_conn_control_round318::send_query(&mut s, body);
    let msgs = read_until_ready(&mut s);
    msgs.iter()
        .find(|m| m.ty == b'N')
        .and_then(|n| field_of(n, b'M'))
}

#[test]
fn a_for_loop_runs_past_a_million() {
    let body = "DO $$ DECLARE n bigint := 0; BEGIN \
                FOR j IN 1..1000001 LOOP n := n + j; END LOOP; RAISE NOTICE '%', n; END $$";
    assert_eq!(noticed(body).as_deref(), Some("500001500001"));
}

#[test]
fn a_while_loop_runs_past_a_million() {
    let body = "DO $$ DECLARE i int := 0; BEGIN \
                WHILE i < 1000001 LOOP i := i + 1; END LOOP; RAISE NOTICE '%', i; END $$";
    assert_eq!(noticed(body).as_deref(), Some("1000001"));
}

#[test]
fn a_bare_loop_runs_past_a_million() {
    let body = "DO $$ DECLARE i int := 0; BEGIN \
                LOOP i := i + 1; EXIT WHEN i >= 1000001; END LOOP; RAISE NOTICE '%', i; END $$";
    assert_eq!(noticed(body).as_deref(), Some("1000001"));
}

#[test]
fn a_cancel_request_stops_a_loop() {
    let dir = unique_tmpdir("loopcancel");
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _child = ChildGuard(raw);
    let addr = addrs.pgwire.expect("pgwire addr");
    let mut s = TcpStream::connect(&addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    send_startup(&mut s, "anyone");
    let (pid, secret) = handshake(&mut s);
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        send_cancel(&addr, pid, secret);
    });
    send_query(&mut s, "DO $$ BEGIN LOOP END LOOP; END $$");
    let mut error = None;
    loop {
        let m = read_message(&mut s);
        match m.ty {
            b'E' => error = Some(String::from_utf8_lossy(&m.body).to_string()),
            b'Z' => break,
            _ => {}
        }
    }
    canceller.join().unwrap();
    let error = error.expect("the loop is cancelled");
    assert!(error.contains("57014"), "{error}");
    assert!(
        error.contains("canceling statement due to user request"),
        "{error}"
    );
}
