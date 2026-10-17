//! 9.2.0 — a backend-level parameter may be set when the connection
//! starts and not after (55P02, as on PostgreSQL 18.6), and ALTER SYSTEM
//! completes as `ALTER SYSTEM`.

use std::io::Write;
use std::net::TcpStream;

use crate::common;
use crate::e2e_pg_extended::{local_spawn, read_until_ready, send_query, unique_tmpdir};

/// A connection whose startup packet asks for `params`.
fn connect_with(addr: &str, params: &[(&str, &str)]) -> TcpStream {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(60)))
        .unwrap();
    let mut body = 196_608u32.to_be_bytes().to_vec();
    body.extend_from_slice(b"user\0anyone\0");
    for (k, v) in params {
        body.extend_from_slice(format!("{k}\0{v}\0").as_bytes());
    }
    body.push(0);
    let mut out = u32::try_from(body.len() + 4)
        .unwrap()
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
    let msgs = read_until_ready(&mut s);
    assert!(msgs.iter().all(|m| m.ty != b'E'), "startup refused");
    s
}

fn field(body: &[u8], code: u8) -> Option<String> {
    body.split(|b| *b == 0)
        .find(|f| f.first() == Some(&code))
        .map(|f| String::from_utf8_lossy(&f[1..]).into_owned())
}

#[test]
fn a_backend_parameter_is_set_at_startup_only() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let addr = addrs.pgwire.as_ref().unwrap();
    let mut s = connect_with(addr, &[("ignore_system_indexes", "on")]);
    send_query(&mut s, "SET ignore_system_indexes = off");
    let msgs = read_until_ready(&mut s);
    let err = msgs.iter().find(|m| m.ty == b'E').expect("SET refused");
    assert_eq!(field(&err.body, b'C').as_deref(), Some("55P02"));
    assert_eq!(
        field(&err.body, b'M').as_deref(),
        Some("parameter \"ignore_system_indexes\" cannot be set after connection start")
    );
    send_query(&mut s, "ALTER SYSTEM SET work_mem = '9MB'");
    let msgs = read_until_ready(&mut s);
    let done = msgs.iter().find(|m| m.ty == b'C').expect("completes");
    assert_eq!(done.body, b"ALTER SYSTEM\0");
}
