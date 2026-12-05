//! 9.2.0 — a long read does not stop the rest of the server while the
//! background maintenance runs (autovacuum, the freezer, auto-analyze), as
//! in PostgreSQL 18.6. Each maintenance tick used to wait for the database
//! as a writer; a waiting writer keeps new readers out, so every statement
//! of every other connection, `pg_cancel_backend` included, waited for the
//! long read to end.

use std::net::TcpStream;
use std::time::{Duration, Instant};

use crate::common::{self, ChildGuard};
use crate::e2e_query_cancel::{handshake, read_message, send_query, send_startup, unique_tmpdir};

/// A statement on another connection answers within this, where it waited
/// for the whole long read before.
const ANSWER_WITHIN: Duration = Duration::from_secs(3);

fn connect(addr: &str, timeout: Duration) -> (TcpStream, u32) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(timeout)).unwrap();
    send_startup(&mut s, "anyone");
    let (pid, _) = handshake(&mut s);
    (s, pid)
}

/// Run `sql` to its ReadyForQuery: the first error, or the text of the
/// first column of the first row.
fn run(s: &mut TcpStream, sql: &str) -> Result<String, String> {
    send_query(s, sql);
    until_ready(s)
}

fn until_ready(s: &mut TcpStream) -> Result<String, String> {
    let mut out = Ok(String::new());
    loop {
        let m = read_message(s);
        match m.ty {
            b'E' if out.is_ok() => out = Err(String::from_utf8_lossy(&m.body).into_owned()),
            b'D' if matches!(&out, Ok(v) if v.is_empty()) => {
                let len = i32::from_be_bytes([m.body[2], m.body[3], m.body[4], m.body[5]]);
                if len > 0 {
                    let text = &m.body[6..6 + len as usize];
                    out = Ok(String::from_utf8_lossy(text).into_owned());
                }
            }
            b'Z' => return out,
            _ => {}
        }
    }
}

/// `sql` on `s`, answered within [`ANSWER_WITHIN`]; a statement held back
/// fails on the connection's read timeout instead of hanging.
fn answered(s: &mut TcpStream, sql: &str) -> String {
    let t = Instant::now();
    // names the statement a read timeout below stopped at
    eprintln!("running {sql}");
    let r = run(s, sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    let took = t.elapsed();
    assert!(
        took < ANSWER_WITHIN,
        "{sql} took {took:?} next to a long read"
    );
    r
}

#[test]
fn other_connections_go_on_during_a_long_read() {
    let dir = unique_tmpdir("maintyield");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .arg("-")
        .arg_path(&dir.join("spg.wal"))
        .with_pgwire()
        .env("SPG_AUTOVACUUM_NAPTIME_MS", "50")
        .env("SPG_FREEZER_TICK_MS", "50")
        .env("SPG_AUTO_ANALYZE_INTERVAL_MS", "200")
        .spawn();
    let _child = ChildGuard(raw);
    let addr = addrs.pgwire.expect("pgwire addr");

    let (mut long, long_pid) = connect(&addr, Duration::from_secs(300));
    for sql in [
        "CREATE TABLE t(a int, s text)",
        "INSERT INTO t SELECT g, md5(g::text) FROM generate_series(1, 300000) g",
        "CREATE TABLE u AS SELECT * FROM t",
        // keyed: a write to a table without a key still takes the whole
        // database, which is a question of its own
        "CREATE TABLE w(a int PRIMARY KEY)",
    ] {
        run(&mut long, sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    let (mut other, _) = connect(&addr, ANSWER_WITHIN);

    send_query(
        &mut long,
        "SELECT count(*) FROM (SELECT s FROM t UNION SELECT s FROM u \
         UNION SELECT s || 'x' FROM t UNION SELECT s || 'y' FROM u \
         UNION SELECT s || 'z' FROM t) x",
    );
    // many maintenance ticks come due while it runs
    std::thread::sleep(Duration::from_secs(1));

    assert_eq!(answered(&mut other, "SELECT 1"), "1");
    answered(&mut other, "INSERT INTO w VALUES (1)");
    assert_eq!(answered(&mut other, "SELECT count(*) FROM w"), "1");

    long.set_nonblocking(true).unwrap();
    let mut probe = [0u8; 1];
    let still_running = matches!(
        long.peek(&mut probe),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock
    );
    long.set_nonblocking(false).unwrap();
    assert!(
        still_running,
        "the long read ended before the other connection's statements: the fixture is too small"
    );

    let cancel = format!("SELECT pg_cancel_backend({long_pid})");
    assert_eq!(answered(&mut other, &cancel), "t");
    // cancelled, or run to its end where the read cannot be interrupted
    match until_ready(&mut long) {
        Ok(_) => {}
        Err(e) => assert!(e.contains("57014"), "{e}"),
    }
}
