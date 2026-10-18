//! 9.2.0 — `inet_client_addr()`, `inet_client_port()`, `inet_server_addr()`
//! and `inet_server_port()` answer the connection's two ends over TCP, as
//! PostgreSQL 18.6 does; they answered NULL, which PostgreSQL gives only
//! over a Unix socket.

use crate::common;
use crate::e2e_error_position_900::{open, query};

#[test]
fn a_tcp_session_knows_both_ends() {
    let dir = common::tmp_base().join(format!("spg-e2e-endpoints-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let addr = addrs.pgwire.as_ref().unwrap();
    let port = addr.rsplit(':').next().unwrap();
    let mut s = open(addr);
    let sql = format!(
        "SELECT inet_client_addr(), inet_client_port() > 0, inet_server_addr(), \
         inet_server_port() = {port}, pg_typeof(inet_client_addr()), \
         pg_typeof(inet_client_port()), inet_client_addr() = inet_server_addr()"
    );
    let msgs = query(&mut s, &sql);
    assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
    let row = msgs.iter().find(|m| m.ty == b'D').expect("a row");
    let mut cells = Vec::new();
    let mut p = 2;
    for _ in 0..u16::from_be_bytes([row.body[0], row.body[1]]) {
        let len = i32::from_be_bytes(row.body[p..p + 4].try_into().unwrap());
        p += 4;
        let len = usize::try_from(len).unwrap();
        cells.push(String::from_utf8_lossy(&row.body[p..p + len]).into_owned());
        p += len;
    }
    // PostgreSQL 18.6 over TCP on loopback
    assert_eq!(
        cells,
        ["127.0.0.1", "t", "127.0.0.1", "t", "inet", "integer", "t"]
    );
}
