//! A client that has read a statement's whole answer finds that connection
//! in `Sleep` from another one, on both MySQL statement commands: the
//! statement used to end only after its last packet had gone out.

use crate::e2e_mysqlwire_query::{
    auth_open_mode, exec_ok, is_result_eof, query_rows, query_scalar, read_packet, send_query,
    spawn, write_packet,
};
use crate::e2e_mysqlwire_stmt::{read_prepare_ok, send_prepare};
use std::net::TcpStream;

const PAIRS: usize = 32;
const ROUNDS: usize = 200;

/// Read one answer to its end: an OK, an ERR, or rows closed by an EOF.
fn read_answer(s: &mut TcpStream) {
    if matches!(read_packet(s).1[0], 0x00 | 0xff) {
        return;
    }
    for _ in 0..2 {
        while !is_result_eof(&read_packet(s).1) {}
    }
}

fn prepare(s: &mut TcpStream, sql: &str) -> Vec<u8> {
    send_prepare(s, sql);
    let mut p = vec![0x17];
    p.extend_from_slice(&read_prepare_ok(s).0.to_le_bytes());
    p.extend_from_slice(&[0, 1, 0, 0, 0]);
    p
}

/// How often `asker` saw `id` running after its answer had been read.
fn seen_running(addr: &str, table: &str) -> Vec<String> {
    let (mut worker, mut asker) = (auth_open_mode(addr), auth_open_mode(addr));
    // a client's request leaves in two writes; held back until the first is
    // acknowledged, the question would come long after the answer
    for s in [&worker, &asker] {
        s.set_nodelay(true).unwrap();
    }
    let id = query_scalar(&mut worker, "SELECT connection_id()");
    exec_ok(&mut worker, &format!("CREATE TABLE {table} (a INT)"));
    let texts = [
        "SELECT 1".to_string(),
        format!("INSERT INTO {table} VALUES (1)"),
        "SELECT nosuch".to_string(),
    ];
    let bound = [
        prepare(&mut worker, "SELECT 1"),
        prepare(&mut worker, &format!("INSERT INTO {table} VALUES (1)")),
    ];
    let mut seen = Vec::new();
    for round in 0..ROUNDS {
        let n = round % (texts.len() + bound.len());
        match texts.get(n) {
            Some(sql) => send_query(&mut worker, sql),
            None => write_packet(&mut worker, 0, &bound[n - texts.len()]),
        }
        read_answer(&mut worker);
        let row = query_rows(&mut asker, "SHOW PROCESSLIST")
            .into_iter()
            .find(|r| r[0].as_deref() == Some(id.as_str()))
            .expect("the worker is connected");
        if row[4].as_deref() != Some("Sleep") || row[7].is_some() {
            seen.push(format!("statement {n}: {row:?}"));
        }
    }
    seen
}

#[test]
fn an_answered_connection_is_idle_in_the_processlist() {
    let (_guard, addr) = spawn();
    let seen: Vec<String> = std::thread::scope(|s| {
        let pairs: Vec<_> = (0..PAIRS)
            .map(|i| {
                let addr = &addr;
                s.spawn(move || seen_running(addr, &format!("t{i}")))
            })
            .collect();
        pairs.into_iter().flat_map(|p| p.join().unwrap()).collect()
    });
    assert!(seen.is_empty(), "{} still running: {seen:#?}", seen.len());
}
