//! 9.2.0 — a statement waiting for a lock sleeps, and leaves the wait at
//! once when cancelled, terminated or shut down.
//!
//! The server used to run the statement again every 100 µs to 5 ms while
//! it waited, so one connection waiting for a row held by an idle
//! transaction cost about a quarter of a core. Its retry loops did not
//! look at `pg_terminate_backend` or a shutdown, and an autocommit or
//! extended-protocol statement did not look at `pg_cancel_backend`
//! either: it went on waiting until the holder ended. PostgreSQL 18.6
//! answers a waiting statement within milliseconds: `57014 canceling
//! statement due to user request` for a cancel, `FATAL 57P01 terminating
//! connection due to administrator command` for a terminate. MySQL 9.7.4
//! answers `KILL QUERY` with `1317 Query execution was interrupted` and
//! drops a connection named by `KILL` without a reply.
//!
//! Every connection here has a read timeout, so a wait that does not end
//! fails the test instead of hanging it.

use crate::common;
use crate::e2e_copy_903::{ok, open, rows};
use crate::e2e_mysqlwire_query as my;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How soon a waiting statement must answer a cancel, a terminate or a
/// shutdown (PostgreSQL: a few milliseconds; the drain deadline is 30 s).
const PROMPT: Duration = Duration::from_secs(3);
/// How long a waiter's socket waits for an answer.
const WAITER_READ: Duration = Duration::from_secs(20);

pub(crate) fn pg_server(name: &str) -> (common::ChildGuard, String) {
    let nanos = common::unique_nanos();
    let dir = common::tmp_base().join(format!("spg-e2e-{name}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    (common::ChildGuard(raw), addrs.pgwire.unwrap())
}

fn send(s: &mut TcpStream, ty: u8, body: &[u8]) {
    let mut out = vec![ty];
    out.extend_from_slice(&(body.len() as u32 + 4).to_be_bytes());
    out.extend_from_slice(body);
    s.write_all(&out).expect("write");
}

fn cstr(sql: &str) -> Vec<u8> {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    b
}

fn field(body: &[u8], code: u8) -> String {
    body.split(|&b| b == 0)
        .find(|f| f.first() == Some(&code))
        .map(|f| String::from_utf8_lossy(&f[1..]).into_owned())
        .unwrap_or_default()
}

/// What a statement ended with: its first error (`SQLSTATE: message`) or
/// its command tag, followed by ` (closed)` when the server then closed the
/// socket, or `timed out` when it said nothing in time.
fn outcome(s: &mut TcpStream) -> String {
    let mut said = String::new();
    loop {
        let mut header = [0u8; 5];
        if let Err(e) = s.read_exact(&mut header) {
            return match e.kind() {
                ErrorKind::WouldBlock | ErrorKind::TimedOut => "timed out".into(),
                _ => format!("{said} (closed)"),
            };
        }
        let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
        let mut body = vec![0u8; len.saturating_sub(4)];
        if s.read_exact(&mut body).is_err() {
            return format!("{said} (closed)");
        }
        match header[0] {
            b'E' if said.is_empty() => {
                said = format!("{}: {}", field(&body, b'C'), field(&body, b'M'));
            }
            b'C' if said.is_empty() => {
                said = String::from_utf8_lossy(&body).trim_end_matches('\0').into();
            }
            b'Z' => return said,
            _ => {}
        }
    }
}

pub(crate) type Waiting = JoinHandle<(String, Instant, TcpStream)>;

/// A connection that runs `setup`, then `sql` on a thread: its backend
/// pid, and the thread, which hands back the outcome and when it came.
pub(crate) fn waiter(addr: &str, setup: &[&str], sql: &str, extended: bool) -> (String, Waiting) {
    let mut s = open(addr);
    for q in setup {
        ok(&mut s, q);
    }
    let pid = rows(&mut s, "SELECT pg_backend_pid()").trim().to_string();
    s.set_read_timeout(Some(WAITER_READ)).unwrap();
    let sql = sql.to_string();
    let h = thread::spawn(move || {
        if extended {
            let mut parse = cstr("");
            parse.extend_from_slice(&cstr(&sql));
            parse.extend_from_slice(&0i16.to_be_bytes());
            send(&mut s, b'P', &parse);
            send(&mut s, b'B', &[0, 0, 0, 0, 0, 0, 0, 0]);
            send(&mut s, b'E', &[0, 0, 0, 0, 0]);
            send(&mut s, b'S', &[]);
        } else {
            send(&mut s, b'Q', &cstr(&sql));
        }
        let r = outcome(&mut s);
        (r, Instant::now(), s)
    });
    (pid, h)
}

/// Until `pid` is reported waiting for a lock.
pub(crate) fn until_waiting(obs: &mut TcpStream, pid: &str) {
    let q = format!(
        "SELECT count(*) FROM pg_stat_activity WHERE pid = {pid} AND wait_event_type = 'Lock'"
    );
    let waiting = common::wait_until(Duration::from_secs(10), || rows(obs, &q) == "1\n");
    assert!(waiting, "backend {pid} never began to wait");
}

/// A table of `n` rows, every one locked by `a`'s open transaction.
pub(crate) fn hold_rows(a: &mut TcpStream, n: u32) {
    ok(a, "CREATE TABLE t (id int PRIMARY KEY, v int)");
    for i in 1..=n {
        ok(a, &format!("INSERT INTO t VALUES ({i}, 0)"));
    }
    ok(a, "BEGIN");
    ok(a, "UPDATE t SET v = 1");
}

pub(crate) fn answered_promptly(what: &str, h: Waiting, since: Instant, want: &str) -> TcpStream {
    let (got, at, s) = h.join().expect("waiter thread");
    assert!(got.starts_with(want), "{what}: want {want:?}, got {got:?}");
    let took = at.duration_since(since);
    assert!(took < PROMPT, "{what} answered after {took:?}");
    s
}

/// The waiter was told its session ended, then the server closed it.
fn terminated_promptly(what: &str, h: Waiting, since: Instant) {
    let mut s = answered_promptly(what, h, since, TERMINATED);
    // a ReadyForQuery may follow the FATAL; the socket closes after it
    let rest = outcome(&mut s);
    assert!(
        rest.ends_with("(closed)"),
        "{what}: the session went on: {rest:?}"
    );
}

const TERMINATED: &str = "57P01: terminating connection due to administrator command";

/// The server's CPU time so far, in milliseconds (`/proc/<pid>/stat`).
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn cpu_ms(pid: u32) -> u64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let after = &stat[stat.rfind(')').unwrap() + 2..];
    let f: Vec<&str> = after.split(' ').collect();
    // fields 14 and 15 of the line, utime and stime; `after` starts at field 3
    let ticks: u64 = f[11].parse::<u64>().unwrap() + f[12].parse::<u64>().unwrap();
    // SAFETY: sysconf with a valid name has no preconditions
    let hz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).unwrap();
    ticks * 1000 / hz
}

/// CPU the server spends over 5 s.
#[cfg(target_os = "linux")]
fn cpu_ms_over_5s(pid: u32) -> u64 {
    let before = cpu_ms(pid);
    thread::sleep(Duration::from_secs(5));
    cpu_ms(pid) - before
}

/// Two waiting connections may cost 600 ms of CPU over 5 s beyond what
/// the idle server spends. Measured on a loaded 16-core runner with a
/// debug build: about 160 ms now; 1700 ms when each try was followed by a
/// 5 ms sleep, as it used to be.
#[cfg(target_os = "linux")]
const WAIT_CPU_MS: u64 = 600;

#[test]
#[cfg(target_os = "linux")]
fn connections_waiting_for_row_locks_sleep() {
    let (child, addr) = pg_server("lockwait-cpu");
    let pid = child.0.id();
    let mut a = open(&addr);
    hold_rows(&mut a, 2);
    thread::sleep(Duration::from_millis(500));
    let idle = cpu_ms_over_5s(pid);
    let (bp, b) = waiter(&addr, &[], "UPDATE t SET v = 2 WHERE id = 1", false);
    let (cp, c) = waiter(
        &addr,
        &["BEGIN"],
        "SELECT v FROM t WHERE id = 2 FOR UPDATE",
        false,
    );
    until_waiting(&mut a, &bp);
    until_waiting(&mut a, &cp);
    let waiting = cpu_ms_over_5s(pid);
    let since = Instant::now();
    ok(&mut a, "COMMIT");
    answered_promptly("the autocommit UPDATE", b, since, "UPDATE 1");
    answered_promptly("the locking read", c, since, "SELECT 1");
    eprintln!("server CPU over 5 s: idle {idle} ms, two connections waiting {waiting} ms");
    assert!(
        waiting <= idle + WAIT_CPU_MS,
        "the server spent {waiting} ms of CPU over 5 s with two connections waiting, {idle} ms idle"
    );
}

#[test]
fn pg_cancel_backend_stops_a_waiting_statement_at_once() {
    let (_child, addr) = pg_server("lockwait-cancel");
    let mut a = open(&addr);
    hold_rows(&mut a, 3);
    let waiters = [
        (
            "an autocommit UPDATE",
            waiter(&addr, &[], "UPDATE t SET v = 2 WHERE id = 1", false),
        ),
        (
            "an extended-protocol UPDATE",
            waiter(&addr, &[], "UPDATE t SET v = 3 WHERE id = 2", true),
        ),
        (
            "a locking read in a transaction",
            waiter(
                &addr,
                &["BEGIN"],
                "SELECT * FROM t WHERE id = 3 FOR UPDATE",
                false,
            ),
        ),
    ];
    for (_, (pid, _)) in &waiters {
        until_waiting(&mut a, pid);
    }
    let since = Instant::now();
    for (_, (pid, _)) in &waiters {
        assert_eq!(
            rows(&mut a, &format!("SELECT pg_cancel_backend({pid})")),
            "t\n"
        );
    }
    let mut streams = Vec::new();
    for (what, (_, h)) in waiters {
        let want = "57014: canceling statement due to user request";
        streams.push(answered_promptly(what, h, since, want));
    }
    // the transaction the locking read was in has failed, as in PostgreSQL
    send(&mut streams[2], b'Q', &cstr("SELECT 1"));
    let next = outcome(&mut streams[2]);
    assert!(next.starts_with("25P02"), "after the cancel: {next:?}");
    ok(&mut a, "ROLLBACK");
    assert_eq!(rows(&mut a, "SELECT v FROM t ORDER BY id"), "0\n0\n0\n");
}

#[test]
fn pg_terminate_backend_ends_a_waiting_session_at_once() {
    let (_child, addr) = pg_server("lockwait-terminate");
    let mut a = open(&addr);
    hold_rows(&mut a, 2);
    let (p1, w1) = waiter(&addr, &[], "UPDATE t SET v = 2 WHERE id = 1", false);
    let (p2, w2) = waiter(&addr, &["BEGIN"], "UPDATE t SET v = 3 WHERE id = 2", false);
    until_waiting(&mut a, &p1);
    until_waiting(&mut a, &p2);
    let since = Instant::now();
    for pid in [&p1, &p2] {
        assert_eq!(
            rows(&mut a, &format!("SELECT pg_terminate_backend({pid})")),
            "t\n"
        );
    }
    terminated_promptly("an autocommit UPDATE", w1, since);
    terminated_promptly("an UPDATE in a transaction", w2, since);
    ok(&mut a, "ROLLBACK");
    assert_eq!(rows(&mut a, "SELECT v FROM t ORDER BY id"), "0\n0\n");
}

#[allow(unsafe_code)]
fn send_sigterm(child: &std::process::Child) {
    let pid = i32::try_from(child.id()).expect("pid fits in i32");
    // SAFETY: kill(2) with a live pid and a valid signal number
    let rc = unsafe { libc::kill(pid, libc::SIGTERM) };
    assert_eq!(rc, 0, "kill: {}", std::io::Error::last_os_error());
}

/// The holder is inside a statement when the stop comes, so the drain
/// lets it finish (it never interrupts a statement under way); the
/// statements waiting for its rows have done nothing and end at once.
#[test]
fn a_shutdown_ends_lock_waits_at_once() {
    let (mut child, addr) = pg_server("lockwait-sigterm");
    let mut a = open(&addr);
    hold_rows(&mut a, 2);
    let mut obs = open(&addr);
    let (p1, w1) = waiter(&addr, &[], "UPDATE t SET v = 2 WHERE id = 1", false);
    let (p2, w2) = waiter(&addr, &["BEGIN"], "UPDATE t SET v = 3 WHERE id = 2", false);
    until_waiting(&mut obs, &p1);
    until_waiting(&mut obs, &p2);
    a.set_read_timeout(Some(WAITER_READ)).unwrap();
    send(&mut a, b'Q', &cstr("SELECT pg_sleep(8)"));
    thread::sleep(Duration::from_millis(300));
    let since = Instant::now();
    send_sigterm(&child.0);
    terminated_promptly("an autocommit UPDATE", w1, since);
    terminated_promptly("an UPDATE in a transaction", w2, since);
    let gone = common::wait_until(Duration::from_secs(40), || {
        child.0.try_wait().is_ok_and(|s| s.is_some())
    });
    assert!(gone, "the server did not exit after SIGTERM");
}

/// A MySQL-wire connection that runs `sql` on a thread: its connection id,
/// and the thread, which hands back the first reply packet (or the read
/// error) and when it came.
fn my_waiter(addr: &str, sql: &str) -> (String, JoinHandle<(std::io::Result<Vec<u8>>, Instant)>) {
    let mut s = my::auth_open_mode(addr);
    let id = my::query_scalar(&mut s, "SELECT CONNECTION_ID()");
    s.set_read_timeout(Some(WAITER_READ)).unwrap();
    let sql = sql.to_string();
    let h = thread::spawn(move || {
        my::send_query(&mut s, &sql);
        let mut hdr = [0u8; 4];
        let r = s.read_exact(&mut hdr).and_then(|()| {
            let len =
                usize::from(hdr[0]) | (usize::from(hdr[1]) << 8) | (usize::from(hdr[2]) << 16);
            let mut payload = vec![0u8; len];
            s.read_exact(&mut payload).map(|()| payload)
        });
        (r, Instant::now())
    });
    (id, h)
}

fn my_holder(addr: &str) -> TcpStream {
    let mut a = my::auth_open_mode(addr);
    my::exec_ok(&mut a, "CREATE TABLE t (id int PRIMARY KEY, v int)");
    my::exec_ok(&mut a, "INSERT INTO t VALUES (1, 0), (2, 0), (3, 0)");
    my::exec_ok(&mut a, "BEGIN");
    my::exec_ok(&mut a, "UPDATE t SET v = 1");
    a
}

#[test]
#[cfg(target_os = "linux")]
fn a_mysql_connection_waiting_for_a_row_lock_sleeps() {
    let (child, addr) = my::spawn();
    let pid = child.0.id();
    let mut a = my_holder(&addr);
    thread::sleep(Duration::from_millis(500));
    let idle = cpu_ms_over_5s(pid);
    let (_, b) = my_waiter(&addr, "UPDATE t SET v = 2 WHERE id = 1");
    let (_, c) = my_waiter(&addr, "UPDATE t SET v = 3 WHERE id = 2");
    thread::sleep(Duration::from_secs(1));
    let waiting = cpu_ms_over_5s(pid);
    my::exec_ok(&mut a, "COMMIT");
    for h in [b, c] {
        let (r, _) = h.join().expect("waiter thread");
        let pkt = r.expect("the waiter's reply");
        assert_eq!(
            pkt[0], 0x00,
            "the waiting UPDATE ends with OK once the holder commits"
        );
    }
    eprintln!("server CPU over 5 s: idle {idle} ms, two connections waiting {waiting} ms");
    assert!(
        waiting <= idle + WAIT_CPU_MS,
        "the server spent {waiting} ms of CPU over 5 s with two connections waiting, {idle} ms idle"
    );
}

#[test]
fn mysql_kill_query_and_kill_end_a_lock_wait_at_once() {
    let (_child, addr) = my::spawn();
    let mut a = my_holder(&addr);
    let (q1, w1) = my_waiter(&addr, "UPDATE t SET v = 2 WHERE id = 1");
    let (q2, w2) = my_waiter(&addr, "SELECT * FROM t WHERE id = 2 FOR UPDATE");
    let (k, w3) = my_waiter(&addr, "UPDATE t SET v = 3 WHERE id = 3");
    thread::sleep(Duration::from_secs(1));
    let since = Instant::now();
    my::exec_ok(&mut a, &format!("KILL QUERY {q1}"));
    my::exec_ok(&mut a, &format!("KILL QUERY {q2}"));
    my::exec_ok(&mut a, &format!("KILL {k}"));
    for (what, h) in [("an autocommit UPDATE", w1), ("a locking read", w2)] {
        let (r, at) = h.join().expect("waiter thread");
        let pkt = r.unwrap_or_else(|e| panic!("{what}: no reply: {e}"));
        let (errno, sqlstate, msg) = my::err_parts(&pkt);
        assert_eq!((errno, sqlstate.as_str()), (1317, "70100"), "{what}: {msg}");
        assert_eq!(msg, "Query execution was interrupted", "{what}");
        assert!(at.duration_since(since) < PROMPT, "{what} answered late");
    }
    // `KILL`: the connection is dropped with no reply
    let (r, at) = w3.join().expect("waiter thread");
    match r {
        Ok(pkt) => panic!("a killed connection got a reply: {pkt:?}"),
        Err(e) => assert!(
            !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
            "a killed connection was not dropped: {e}"
        ),
    }
    assert!(
        at.duration_since(since) < PROMPT,
        "the killed connection was dropped late"
    );
    my::exec_ok(&mut a, "ROLLBACK");
}
