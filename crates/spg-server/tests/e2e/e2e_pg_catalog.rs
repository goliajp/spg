//! v4.6 PG-wire pg_catalog subset e2e.
//!
//! Verifies that the PG-wire shim synthesizes responses for common
//! pg_catalog probes — enough that a basic PG client doesn't
//! immediately bail when browsing.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

fn local_spawn(db: &std::path::Path) -> (std::process::Child, common::ServerAddrs) {
    common::ServerBuilder::new()
        .arg_path(db)
        .with_pgwire()
        .spawn()
}

const READ_TIMEOUT: Duration = Duration::from_secs(3);

fn unique_tmpdir() -> PathBuf {
    let nanos = crate::common::unique_nanos();
    let p = crate::common::tmp_base().join(format!("spg-e2e-pgcat-{nanos}"));
    std::fs::create_dir_all(&p).unwrap();
    p
}

struct PgMessage {
    ty: u8,
    body: Vec<u8>,
}

fn read_message(s: &mut TcpStream) -> PgMessage {
    let mut header = [0u8; 5];
    s.read_exact(&mut header).expect("header");
    let ty = header[0];
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let body_len = len.saturating_sub(4);
    let mut body = vec![0u8; body_len];
    if body_len > 0 {
        s.read_exact(&mut body).expect("body");
    }
    PgMessage { ty, body }
}

fn send_startup(s: &mut TcpStream, user: &str) {
    let mut body = Vec::new();
    body.extend_from_slice(&196608u32.to_be_bytes());
    body.extend_from_slice(b"user\0");
    body.extend_from_slice(user.as_bytes());
    body.push(0);
    body.push(0);
    let total = (body.len() + 4) as u32;
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
}

fn send_query(s: &mut TcpStream, sql: &str) {
    let mut body = Vec::with_capacity(sql.len() + 1);
    body.extend_from_slice(sql.as_bytes());
    body.push(0);
    let total = (body.len() + 4) as u32;
    let mut out = Vec::with_capacity(body.len() + 5);
    out.push(b'Q');
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
}

fn read_until_ready(s: &mut TcpStream) -> Vec<PgMessage> {
    let mut out = Vec::new();
    loop {
        let m = read_message(s);
        let z = m.ty == b'Z';
        out.push(m);
        if z {
            return out;
        }
    }
}

/// Open mode (no admin password) → no auth phase.
fn connect_open(addr: &str) -> TcpStream {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    send_startup(&mut s, "anyone");
    // AuthOk + ParameterStatus(s) + BackendKeyData + ReadyForQuery
    let _ = read_until_ready(&mut s);
    s
}

/// Count DataRow + DataRowBatch messages until ReadyForQuery.
fn run_query_count_rows(s: &mut TcpStream, sql: &str) -> (Vec<PgMessage>, usize) {
    send_query(s, sql);
    let msgs = read_until_ready(s);
    let n = msgs.iter().filter(|m| m.ty == b'D').count();
    (msgs, n)
}

#[test]
fn pg_class_returns_user_tables() {
    let dir = unique_tmpdir();
    let db = dir.join("spg.db");

    let (raw, addrs) = local_spawn(&db);
    let mut child = common::ChildGuard(raw);
    let mut s = connect_open(addrs.pgwire.as_ref().unwrap());

    // Seed two tables via the PG-wire native simple-query path.
    send_query(&mut s, "CREATE TABLE alpha (id INT NOT NULL)");
    let _ = read_until_ready(&mut s);
    send_query(&mut s, "CREATE TABLE beta (id INT NOT NULL)");
    let _ = read_until_ready(&mut s);

    // v7.39 (round 623) — this counted an UNFILTERED
    // `SELECT relname FROM pg_class` and asserted exactly 2, which was only
    // true because SPG's catalogs did not describe themselves. On PG that
    // query answers hundreds of rows; it is the namespace filter that makes
    // it two, and every tool that wants "the user's tables" writes it.
    let (msgs, n) = run_query_count_rows(
        &mut s,
        "SELECT c.relname FROM pg_catalog.pg_class c \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = 'public' AND c.relkind = 'r'",
    );
    assert!(
        msgs.iter().any(|m| m.ty == b'T'),
        "expected RowDescription in pg_class response"
    );
    assert_eq!(n, 2, "expected 2 user tables in pg_class");
    // …and the catalogs are in pg_catalog, which is what keeps them out of
    // the query above.
    let (_, n) = run_query_count_rows(
        &mut s,
        "SELECT c.relname FROM pg_catalog.pg_class c \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = 'pg_catalog' AND c.relname IN \
         ('pg_class', 'pg_attribute', 'pg_type', 'pg_proc', 'pg_namespace')",
    );
    assert_eq!(n, 5, "the catalogs must describe themselves");
}

#[test]
fn pg_namespace_returns_public() {
    let dir = unique_tmpdir();
    let db = dir.join("spg.db");

    let (raw, addrs) = local_spawn(&db);
    let mut child = common::ChildGuard(raw);
    let mut s = connect_open(addrs.pgwire.as_ref().unwrap());

    // v7.39 — the engine meta view serves pg_namespace (the canned wire
    // response is gone). Round 661 added `spg_catalog`, which holds the 86
    // functions SPG answers that PG18 does not have — they used to claim
    // `pg_catalog`, i.e. PostgreSQL provenance.
    let (_msgs, n) = run_query_count_rows(&mut s, "SELECT * FROM pg_catalog.pg_namespace");
    assert_eq!(
        n, 5,
        "expected pg_catalog / pg_toast / public / information_schema / pg_spg"
    );
}

#[test]
fn pg_database_returns_spg() {
    let dir = unique_tmpdir();
    let db = dir.join("spg.db");

    let (raw, addrs) = local_spawn(&db);
    let mut child = common::ChildGuard(raw);
    let mut s = connect_open(addrs.pgwire.as_ref().unwrap());

    let (_msgs, n) = run_query_count_rows(
        &mut s,
        "SELECT * FROM pg_database WHERE datname = current_database()",
    );
    assert_eq!(n, 1, "expected the session's own database row");
}

#[test]
fn current_database_returns_text() {
    let dir = unique_tmpdir();
    let db = dir.join("spg.db");

    let (raw, addrs) = local_spawn(&db);
    let mut child = common::ChildGuard(raw);
    let mut s = connect_open(addrs.pgwire.as_ref().unwrap());

    let (msgs, n) = run_query_count_rows(&mut s, "SELECT current_database()");
    assert_eq!(n, 1);
    // Find the DataRow and check it contains "spg"
    let dr = msgs.iter().find(|m| m.ty == b'D').unwrap();
    let payload = &dr.body;
    // [u16 col_count][i32 len][bytes...]
    assert_eq!(u16::from_be_bytes([payload[0], payload[1]]), 1);
    let len = i32::from_be_bytes([payload[2], payload[3], payload[4], payload[5]]);
    let s = std::str::from_utf8(&payload[6..6 + len as usize]).unwrap();
    assert_eq!(s, "spg");
}

#[test]
fn pg_tables_returns_two_rows() {
    let dir = unique_tmpdir();
    let db = dir.join("spg.db");

    let (raw, addrs) = local_spawn(&db);
    let mut child = common::ChildGuard(raw);
    let mut s = connect_open(addrs.pgwire.as_ref().unwrap());
    send_query(&mut s, "CREATE TABLE t1 (id INT NOT NULL)");
    let _ = read_until_ready(&mut s);
    send_query(&mut s, "CREATE TABLE t2 (id INT NOT NULL)");
    let _ = read_until_ready(&mut s);

    // the system's own tables are listed too, as PostgreSQL lists them
    let (_msgs, n) = run_query_count_rows(
        &mut s,
        "SELECT * FROM pg_catalog.pg_tables WHERE schemaname NOT IN ('pg_catalog', 'information_schema')",
    );
    assert_eq!(n, 2);
}
