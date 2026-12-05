//! 9.2.0 — a long read does not stop the rest of the server while the
//! background maintenance runs (autovacuum, the freezer, auto-analyze), as
//! in PostgreSQL 18.6. Each maintenance tick used to wait for the database
//! as a writer; a waiting writer keeps new readers out, so every statement
//! of every other connection, `pg_cancel_backend` included, waited for the
//! long read to end. A connection's start and end waited the same way, so
//! no new client could connect while the read ran.

use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::common::{self, ChildGuard};
use crate::e2e_query_cancel::{handshake, read_message, send_query, send_startup, unique_tmpdir};

/// A statement on another connection answers within this, where it waited
/// for the whole long read before.
pub(crate) const ANSWER_WITHIN: Duration = Duration::from_secs(3);

pub(crate) fn connect(addr: &str, timeout: Duration) -> (TcpStream, u32) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(timeout)).unwrap();
    send_startup(&mut s, "anyone");
    let (pid, _) = handshake(&mut s);
    (s, pid)
}

/// Run `sql` to its ReadyForQuery: the first error, or the text of the
/// first column of the first row.
pub(crate) fn run(s: &mut TcpStream, sql: &str) -> Result<String, String> {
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
pub(crate) fn answered(s: &mut TcpStream, sql: &str) -> String {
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

/// A server on `dir` with its maintenance ticking every few milliseconds:
/// its pgwire and mysql-wire addresses.
pub(crate) fn server(dir: &Path) -> (ChildGuard, String, String) {
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .arg("-")
        .arg_path(&dir.join("spg.wal"))
        .with_pgwire()
        .with_mysqlwire()
        .env("SPG_AUTOVACUUM_NAPTIME_MS", "50")
        .env("SPG_FREEZER_TICK_MS", "50")
        .env("SPG_AUTO_ANALYZE_INTERVAL_MS", "200")
        .spawn();
    let pg = addrs.pgwire.expect("pgwire addr");
    (
        ChildGuard(raw),
        pg,
        addrs.mysqlwire.expect("mysql-wire addr"),
    )
}

/// A server with its maintenance ticking, and a connection ready to run a
/// read of several seconds on it.
fn long_read() -> (ChildGuard, String, TcpStream, u32) {
    let (child, addr, _) = server(&unique_tmpdir("maintyield"));
    let (long, long_pid) = tables(&addr);
    (child, addr, long, long_pid)
}

/// The tables the tests use, and the connection the long read runs on.
fn tables(addr: &str) -> (TcpStream, u32) {
    let (mut long, long_pid) = connect(addr, Duration::from_secs(300));
    for sql in [
        "CREATE TABLE t(a int, s text)",
        "INSERT INTO t SELECT g, md5(g::text) FROM generate_series(1, 300000) g",
        "CREATE TABLE u AS SELECT * FROM t",
        "CREATE TABLE w(a int PRIMARY KEY)",
        // no key: its writes waited for the whole database, and while
        // queued held back every new statement, the cancel included
        "CREATE TABLE wk(a int, at timestamptz)",
    ] {
        run(&mut long, sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    (long, long_pid)
}

fn start(long: &mut TcpStream) {
    send_query(
        long,
        "SELECT count(*) FROM (SELECT s FROM t UNION SELECT s FROM u \
         UNION SELECT s || 'x' FROM t UNION SELECT s || 'y' FROM u \
         UNION SELECT s || 'z' FROM t) x",
    );
    // many maintenance ticks come due while it runs
    std::thread::sleep(Duration::from_secs(1));
}

/// Cancel the long read from `other`, once sure it ran past what was asked
/// next to it.
pub(crate) fn cancel(long: &mut TcpStream, long_pid: u32, other: &mut TcpStream) {
    long.set_nonblocking(true).unwrap();
    let mut probe = [0u8; 1];
    let still_running = matches!(
        long.peek(&mut probe),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock
    );
    long.set_nonblocking(false).unwrap();
    assert!(
        still_running,
        "the long read ended before the statements next to it: the fixture is too small"
    );
    let cancel = format!("SELECT pg_cancel_backend({long_pid})");
    assert_eq!(answered(other, &cancel), "t");
    // cancelled, or run to its end where the read cannot be interrupted
    match until_ready(long) {
        Ok(_) => {}
        Err(e) => assert!(e.contains("57014"), "{e}"),
    }
}

#[test]
fn other_connections_go_on_during_a_long_read() {
    let (_child, addr, mut long, long_pid) = long_read();
    let (mut other, _) = connect(&addr, ANSWER_WITHIN);
    start(&mut long);

    assert_eq!(answered(&mut other, "SELECT 1"), "1");
    answered(&mut other, "INSERT INTO w VALUES (1)");
    assert_eq!(answered(&mut other, "SELECT count(*) FROM w"), "1");
    cancel(&mut long, long_pid, &mut other);
}

#[test]
fn writes_to_a_table_without_a_key_go_on_during_a_long_read() {
    let (_child, addr, mut long, long_pid) = long_read();
    let (mut other, _) = connect(&addr, ANSWER_WITHIN);
    start(&mut long);

    answered(&mut other, "INSERT INTO wk VALUES (1, now())");
    answered(
        &mut other,
        "INSERT INTO wk SELECT g, now() FROM generate_series(2, 3) g",
    );
    answered(&mut other, "BEGIN");
    answered(&mut other, "INSERT INTO wk VALUES (4, now())");
    answered(&mut other, "COMMIT");
    assert_eq!(answered(&mut other, "SELECT count(*) FROM wk"), "4");
    cancel(&mut long, long_pid, &mut other);
}

#[test]
fn connections_open_and_close_during_a_long_read() {
    let (_child, addr, mut long, long_pid) = long_read();
    start(&mut long);

    // each one's end runs before the next one's start
    for _ in 0..3 {
        let t = Instant::now();
        eprintln!("connecting");
        let (mut c, _) = connect(&addr, ANSWER_WITHIN);
        assert!(
            t.elapsed() < ANSWER_WITHIN,
            "connecting took {:?}",
            t.elapsed()
        );
        assert_eq!(answered(&mut c, "SELECT 1"), "1");
        drop(c);
        std::thread::sleep(Duration::from_millis(300));
    }
    let (mut c, _) = connect(&addr, ANSWER_WITHIN);
    cancel(&mut long, long_pid, &mut c);
}

/// The keyless rows written beside a long read are logged as rows; a
/// `kill -9` brings back exactly what the live server answered, with a
/// serial column and a transaction that goes on as statements after it.
#[test]
fn keyless_rows_written_during_a_long_read_survive_a_crash() {
    let dir = unique_tmpdir("maintyield-crash");
    let (mut child, addr, _) = server(&dir);
    let (mut long, long_pid) = connect(&addr, Duration::from_secs(300));
    let (mut a, _) = connect(&addr, ANSWER_WITHIN);
    for sql in [
        "CREATE TABLE w(a int PRIMARY KEY)",
        "CREATE TABLE wk(a int, at timestamptz)",
        "CREATE TABLE ws(id serial, a int)",
        "INSERT INTO wk VALUES (0, now()), (2, now())",
    ] {
        answered(&mut a, sql);
    }
    // a long read with no large table behind it, which the restart would
    // take longer to load than the server is given to start
    send_query(
        &mut long,
        "SELECT count(*) FROM generate_series(1, 6000) a, generate_series(1, 6000) b",
    );
    std::thread::sleep(Duration::from_secs(1));
    answered(&mut a, "INSERT INTO wk VALUES (1, now()), (1, now())");
    answered(
        &mut a,
        "INSERT INTO wk SELECT g, clock_timestamp() FROM generate_series(3, 4) g",
    );
    answered(&mut a, "BEGIN");
    answered(&mut a, "INSERT INTO wk VALUES (5, now())");
    answered(&mut a, "INSERT INTO w VALUES (5)");
    let (mut b, _) = connect(&addr, ANSWER_WITHIN);
    answered(&mut b, "INSERT INTO wk VALUES (6, now())");
    answered(&mut a, "COMMIT");
    answered(&mut b, "BEGIN");
    answered(&mut b, "INSERT INTO wk VALUES (99, now())");
    answered(&mut b, "ROLLBACK");
    cancel(&mut long, long_pid, &mut a);
    // a transaction that inserts and then updates a row it did not write
    // goes on as statements, its rows so far logged first
    for sql in [
        "BEGIN",
        "INSERT INTO wk VALUES (7, now())",
        "UPDATE wk SET a = 10 WHERE a = 0",
        "INSERT INTO ws(a) VALUES (1), (2)",
        "COMMIT",
        "INSERT INTO ws(a) VALUES (3)",
        "DELETE FROM wk WHERE a = 2",
    ] {
        answered(&mut a, sql);
    }
    let reads = [
        "SELECT string_agg(a || '|' || at, ',' ORDER BY a, at) FROM wk",
        "SELECT string_agg(id || '|' || a, ',' ORDER BY id) FROM ws",
        "SELECT string_agg(a::text, ',' ORDER BY a) FROM w",
    ];
    let live: Vec<String> = reads.iter().map(|r| answered(&mut a, r)).collect();
    assert_eq!(live[0].split(',').count(), 8, "{live:?}");
    drop((a, b, long));
    child.0.kill().expect("kill -9");
    let _ = child.0.wait();
    let (_child, addr, _) = server(&dir);
    let (mut c, _) = connect(&addr, Duration::from_secs(30));
    let after: Vec<String> = reads.iter().map(|r| answered(&mut c, r)).collect();
    assert_eq!(after, live);
}

/// A MySQL client starts and ends next to a long read too: as writers,
/// its connection's start waited for the read and its end held back every
/// new statement until the read ended. MySQL 9.7.4 answers at once.
#[test]
fn mysql_connections_open_and_close_during_a_long_read() {
    let (_child, addr, my) = server(&unique_tmpdir("maintyield-my"));
    let (mut long, long_pid) = tables(&addr);
    start(&mut long);
    for _ in 0..3 {
        let t = Instant::now();
        eprintln!("connecting over mysql-wire");
        let mut c = mysql_connect(&my);
        assert_eq!(
            crate::e2e_mysqlwire_query::query_scalar(&mut c, "SELECT 1"),
            "1"
        );
        let took = t.elapsed();
        assert!(took < ANSWER_WITHIN, "connecting took {took:?}");
        drop(c);
        std::thread::sleep(Duration::from_millis(300));
    }
    let (mut c, _) = connect(&addr, ANSWER_WITHIN);
    cancel(&mut long, long_pid, &mut c);
}

/// A mysql-wire handshake whose every read gives up after [`ANSWER_WITHIN`].
fn mysql_connect(addr: &str) -> TcpStream {
    use crate::e2e_mysqlwire_query::{build_handshake_response, read_packet, write_packet};
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(ANSWER_WITHIN)).unwrap();
    let _greeting = read_packet(&mut s);
    write_packet(&mut s, 1, &build_handshake_response("anyone"));
    let (_seq, ok) = read_packet(&mut s);
    assert_eq!(ok[0], 0x00, "expected OK after auth, got {:#x}", ok[0]);
    s
}
