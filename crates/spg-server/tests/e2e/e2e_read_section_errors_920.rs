//! 9.2.0 — a statement that fails in a read section leaves the server up.
//!
//! An autocommit statement that fails puts back the catalog from before
//! it. Whether it had one to put back was asked of `is_readonly`, while
//! whether it ran next to other connections' statements is asked of the
//! section rules, and the two disagree about `SET ROLE` and `SET SESSION
//! AUTHORIZATION`. Naming a role that does not exist made either one
//! write the shared database on its way out, and the release server
//! aborted: any connection could stop it with one statement.
//! PostgreSQL 18.6 answers 22023 `role "…" does not exist`: both are
//! settings there, checked as one.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

fn msg(s: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut h = [0u8; 5];
    s.read_exact(&mut h).expect("pg header");
    let len = u32::from_be_bytes([h[1], h[2], h[3], h[4]]) as usize;
    let mut body = vec![0u8; len.saturating_sub(4)];
    if !body.is_empty() {
        s.read_exact(&mut body).expect("pg body");
    }
    (h[0], body)
}

fn connect(addr: &str) -> TcpStream {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let mut body = 196_608u32.to_be_bytes().to_vec();
    body.extend_from_slice(b"user\0bench\0\0");
    let mut out = ((body.len() + 4) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
    while msg(&mut s).0 != b'Z' {}
    s
}

/// Simple query: the command tag, or the error as `CODE message`.
fn q(s: &mut TcpStream, sql: &str) -> Result<String, String> {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    let mut out = vec![b'Q'];
    out.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&b);
    s.write_all(&out).unwrap();
    let (mut tag, mut err) = (String::new(), None);
    loop {
        let (ty, body) = msg(s);
        match ty {
            b'C' => tag = String::from_utf8_lossy(&body[..body.len() - 1]).into_owned(),
            b'E' => {
                let (mut code, mut text) = (String::new(), String::new());
                for field in body.split(|b| *b == 0) {
                    match field.first() {
                        Some(b'C') => code = String::from_utf8_lossy(&field[1..]).into_owned(),
                        Some(b'M') => text = String::from_utf8_lossy(&field[1..]).into_owned(),
                        _ => {}
                    }
                }
                err = Some(format!("{code} {text}"));
            }
            b'Z' => return err.map_or(Ok(tag), Err),
            _ => {}
        }
    }
}

#[test]
fn naming_a_missing_role_is_an_error_not_a_stopped_server() {
    let dir = common::tmp_base().join(format!(
        "spg-read-section-errors-920-{}",
        common::unique_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    let mut server = common::ChildGuard(child);
    let addr = addrs.pgwire.expect("pgwire");
    let mut s = connect(&addr);
    q(&mut s, "CREATE TABLE t (id int)").unwrap();
    for sql in [
        "SET ROLE nosuchrole",
        "SET SESSION AUTHORIZATION nosuchrole",
    ] {
        assert_eq!(
            q(&mut s, sql),
            Err("22023 role \"nosuchrole\" does not exist".to_string()),
            "{sql}"
        );
        assert_eq!(
            q(&mut s, "INSERT INTO t VALUES (1)").as_deref(),
            Ok("INSERT 0 1")
        );
    }
    assert_eq!(
        q(&mut connect(&addr), "SELECT 1").as_deref(),
        Ok("SELECT 1")
    );
    assert!(server.0.try_wait().unwrap().is_none(), "the server exited");
    drop(server);
    std::fs::remove_dir_all(&dir).ok();
}

/// After a materialized view was refreshed, a read in a transaction took
/// the committed catalog for writing to switch row capture, and the server
/// stopped.
#[test]
fn a_read_in_a_transaction_after_a_refresh_leaves_the_server_up() {
    use crate::e2e_drop_column_920::{one, start};
    use crate::e2e_table_locks_920::{ok, unique_dir};
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (id int PRIMARY KEY, a int)",
        "CREATE MATERIALIZED VIEW mv AS SELECT * FROM t",
        "REFRESH MATERIALIZED VIEW mv",
        "BEGIN",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT count(*) FROM mv"), "0");
    ok(&mut s, "ROLLBACK");
    assert_eq!(one(&mut s, "SELECT 42"), "42");
    child.kill().unwrap();
    child.wait().unwrap();
}
