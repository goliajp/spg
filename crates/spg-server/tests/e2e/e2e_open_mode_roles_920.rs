//! 9.2.0 — with no password demanded (no role has one and no pg_hba.conf
//! file), a login that names a role is that role, judged by its own
//! attributes and grants as PostgreSQL 18.6 judges a `trust` login: bob
//! reads only what he was granted and cannot set a superuser parameter, a
//! NOLOGIN role is refused with a FATAL. A name that is no role still logs
//! in as the superuser, as SPG's open mode always has (PostgreSQL refuses
//! it), so a client following the documented `-U bench` keeps working.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use crate::common;
use crate::e2e_error_position_900::{PgMessage, field, query, read_until_ready, run};

fn startup(addr: &str, user: &str) -> TcpStream {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut body = Vec::new();
    body.extend_from_slice(&196_608_u32.to_be_bytes());
    body.extend_from_slice(format!("user\0{user}\0\0").as_bytes());
    let total = u32::try_from(body.len() + 4).unwrap();
    s.write_all(&total.to_be_bytes()).unwrap();
    s.write_all(&body).unwrap();
    s
}

fn first_message(s: &mut TcpStream) -> PgMessage {
    let mut header = [0u8; 5];
    s.read_exact(&mut header).unwrap();
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let mut body = vec![0u8; len - 4];
    s.read_exact(&mut body).unwrap();
    PgMessage {
        ty: header[0],
        body,
    }
}

/// `(SQLSTATE, message)` of the error `sql` is refused with, or the rows.
fn answer(s: &mut TcpStream, sql: &str) -> String {
    let msgs = query(s, sql);
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        return format!(
            "{}: {}",
            field(&e.body, b'C').unwrap_or_default(),
            field(&e.body, b'M').unwrap_or_default()
        );
    }
    msgs.iter()
        .filter(|m| m.ty == b'D')
        .map(|m| {
            // one or two text columns
            let n = u16::from_be_bytes([m.body[0], m.body[1]]) as usize;
            let mut p = 2;
            let mut cells = Vec::new();
            for _ in 0..n {
                let len =
                    i32::from_be_bytes([m.body[p], m.body[p + 1], m.body[p + 2], m.body[p + 3]]);
                p += 4;
                let len = usize::try_from(len).unwrap_or(0);
                cells.push(String::from_utf8_lossy(&m.body[p..p + len]).into_owned());
                p += len;
            }
            cells.join("|")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_trusted_login_is_the_role_it_names() {
    let dir = common::tmp_base().join(format!("spg-e2e-openroles-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let addr = addrs.pgwire.as_ref().unwrap();
    let mut admin = startup(addr, "postgres");
    read_until_ready(&mut admin);
    for sql in [
        "CREATE ROLE bob LOGIN",
        "CREATE ROLE nl NOLOGIN",
        "CREATE TABLE secret (x int)",
        "INSERT INTO secret VALUES (42)",
        "CREATE TABLE open (x int)",
        "INSERT INTO open VALUES (7)",
        "GRANT SELECT ON open TO bob",
    ] {
        run(&mut admin, sql);
    }
    let mut bob = startup(addr, "bob");
    read_until_ready(&mut bob);
    // PostgreSQL 18.6 under trust, line for line
    for (sql, want) in [
        (
            "SELECT current_user, (SELECT rolsuper FROM pg_roles WHERE rolname = current_user)",
            "bob|f",
        ),
        (
            "SELECT x FROM secret",
            "42501: permission denied for table secret",
        ),
        ("SELECT x FROM open", "7"),
        (
            "SET log_statement = 'all'",
            "42501: permission denied to set parameter \"log_statement\"",
        ),
        (
            "INSERT INTO open VALUES (8)",
            "42501: permission denied for table open",
        ),
    ] {
        assert_eq!(answer(&mut bob, sql), want, "{sql}");
    }
    let mut nl = startup(addr, "nl");
    let refused = first_message(&mut nl);
    assert_eq!(refused.ty, b'E');
    assert_eq!(field(&refused.body, b'V').as_deref(), Some("FATAL"));
    assert_eq!(field(&refused.body, b'C').as_deref(), Some("28000"));
    assert_eq!(
        field(&refused.body, b'M').as_deref(),
        Some("role \"nl\" is not permitted to log in")
    );
    let mut stranger = startup(addr, "bench");
    read_until_ready(&mut stranger);
    assert_eq!(answer(&mut stranger, "SELECT x FROM secret"), "42");
}
