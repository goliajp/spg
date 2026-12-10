//! 9.2.0 — `statement_timeout` and `pg_cancel_backend` stop a statement
//! inside its in-memory loops: DISTINCT, UNION, a sort, a hash join's
//! build and GROUP BY. PostgreSQL 18.6 ends each of these with 57014 at
//! about the time asked for. SPG checked only while scanning, so a sort
//! or a join over 300k rows ran to the end under a timeout of a fifth of
//! its time, and DISTINCT over composite values ran for minutes past it.
//!
//! Each shape is timed without a limit, then interrupted at two fractions
//! of that time. If it legitimately finishes before its statement timeout,
//! or has already answered when a `pg_cancel_backend` is answered, it is
//! timed again and the new time calibrates the next attempt: a loaded
//! runner can stretch the calibrating run several times over the runs
//! after it, and a cancel that reaches an idle backend is a no-op. A fast
//! runner finishes 300k rows too soon to cut, so the tables double until
//! each shape takes long enough. Every read has a timeout.
//!
//! The server runs without autovacuum, the freezer and auto-analyze:
//! each takes the engine's write lock, which waits for the long read, and
//! every new statement queues behind the waiting writer,
//! `pg_cancel_backend` included.

use std::net::TcpStream;
use std::time::{Duration, Instant};

use crate::common;
use crate::e2e_conn_control_round318::{
    PgMessage, field_of, open, read_until_ready, scalar, send_query,
};

const ROWS: usize = 300_000;

fn run(s: &mut TcpStream, sql: &str) -> (Vec<PgMessage>, Duration) {
    let began = Instant::now();
    send_query(s, sql);
    let msgs = read_until_ready(s);
    let took = began.elapsed();
    assert!(
        msgs.last().is_some_and(|m| m.ty == b'Z'),
        "`{sql}` did not answer within the read timeout"
    );
    (msgs, took)
}

fn error(msgs: &[PgMessage]) -> Option<(String, String)> {
    let e = msgs.iter().find(|m| m.ty == b'E')?;
    Some((field_of(e, b'C')?, field_of(e, b'M')?))
}

fn ok(s: &mut TcpStream, sql: &str) {
    let (msgs, _) = run(s, sql);
    assert_eq!(error(&msgs), None, "`{sql}`");
}

const SHAPES: [&str; 5] = [
    "SELECT count(*) FROM (SELECT DISTINCT s FROM t) x",
    "SELECT count(*) FROM (SELECT s FROM t UNION SELECT s FROM u) x",
    "SELECT s FROM t ORDER BY s DESC, a LIMIT 1 OFFSET {last}",
    "SELECT count(*) FROM t JOIN u ON t.s = u.s",
    "SELECT count(*) FROM (SELECT s, count(*) FROM t GROUP BY s) x",
];

fn seeded() -> (common::ChildGuard, String, TcpStream) {
    let dir = common::tmp_base().join(format!("spg-e2e-longloop-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .env("SPG_AUTOVACUUM", "off")
        .env("SPG_FREEZER_DISABLE", "1")
        .env("SPG_AUTO_ANALYZE_INTERVAL_MS", "0")
        .with_pgwire()
        .spawn();
    let guard = common::ChildGuard(child);
    let addr = addrs.pgwire.expect("pgwire addr");
    let mut s = open(&addr, "anyone");
    s.set_read_timeout(Some(Duration::from_secs(120))).unwrap();
    ok(&mut s, "CREATE TABLE t (a INT, s TEXT)");
    ok(
        &mut s,
        &format!("INSERT INTO t SELECT g, md5(g::text) FROM generate_series(1, {ROWS}) g"),
    );
    ok(&mut s, "CREATE TABLE u AS SELECT * FROM t");
    (guard, addr, s)
}

/// A shape with the offset of the last row filled in.
fn shape(sql: &str, rows: usize) -> String {
    sql.replace("{last}", &(rows - 1).to_string())
}

/// How long `sql` takes to finish, doubling both tables until that is
/// long enough to cut short; `rows` follows the tables' size.
fn full_run(s: &mut TcpStream, template: &str, rows: &mut usize) -> (String, Duration) {
    loop {
        let sql = shape(template, *rows);
        let (msgs, took) = run(s, &sql);
        assert_eq!(error(&msgs), None, "`{sql}`");
        if took >= Duration::from_millis(500) {
            return (sql, took);
        }
        assert!(
            *rows < 16 * ROWS,
            "`{sql}` over {rows} rows took only {took:?}: too short to interrupt"
        );
        for table in ["t", "u"] {
            ok(
                s,
                &format!(
                    "INSERT INTO {table} SELECT a + {rows}, md5((a + {rows})::text) FROM {table}"
                ),
            );
        }
        *rows *= 2;
    }
}

/// The tenths of a shape's full time at which it is interrupted: early,
/// while it may still be scanning, and late, inside its in-memory loops.
const CUTS: [u32; 2] = [2, 4];

/// Interrupted, the statement still frees what it built, and a loaded
/// runner stretches that, so it may take up to half its full time more.
fn assert_cut(
    sql: &str,
    msgs: &[PgMessage],
    took: Duration,
    cut: Duration,
    full: Duration,
    message: &str,
) {
    assert_eq!(
        error(msgs),
        Some(("57014".to_string(), message.to_string())),
        "`{sql}` interrupted at {cut:?} answered after {took:?} (it finishes in {full:?})"
    );
    assert!(
        took < cut + full / 2,
        "`{sql}` interrupted at {cut:?} stopped only after {took:?}; it finishes in {full:?}"
    );
}

fn assert_timeout_cut(s: &mut TcpStream, sql: &str, mut full: Duration, tenths: u32) -> Duration {
    for _ in 0..3 {
        let cut_ms = ((full * tenths / 10).as_millis() as u64).max(1);
        let cut = Duration::from_millis(cut_ms);
        ok(s, &format!("SET statement_timeout = '{cut_ms}ms'"));
        let (msgs, took) = run(s, sql);
        ok(s, "RESET statement_timeout");
        if error(&msgs).is_none() && took < cut {
            full = took;
            continue;
        }
        assert_cut(
            sql,
            &msgs,
            took,
            cut,
            full,
            "canceling statement due to statement timeout",
        );
        return full;
    }
    panic!("`{sql}` kept finishing before the timeout; the last run took {full:?}");
}

#[test]
fn statement_timeout_stops_the_in_memory_loops() {
    let (_g, _addr, mut s) = seeded();
    let mut rows = ROWS;
    for template in SHAPES {
        let (sql, mut full) = full_run(&mut s, template, &mut rows);
        for tenths in CUTS {
            full = assert_timeout_cut(&mut s, &sql, full, tenths);
        }
    }
    ok(&mut s, "SELECT count(*) FROM t");
}

/// Whether the reply to the statement in flight has started to arrive.
fn answered(s: &TcpStream) -> bool {
    s.set_nonblocking(true).unwrap();
    let peeked = s.peek(&mut [0u8; 1]);
    s.set_nonblocking(false).unwrap();
    match peeked {
        Ok(n) => n > 0,
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => false,
        Err(e) => panic!("peek: {e}"),
    }
}

fn assert_cancel_cut(
    s: &mut TcpStream,
    other: &mut TcpStream,
    pid: &str,
    sql: &str,
    mut full: Duration,
    tenths: u32,
) -> Duration {
    for _ in 0..3 {
        let began = Instant::now();
        send_query(s, sql);
        std::thread::sleep(full * tenths / 10);
        assert_eq!(
            scalar(other, &format!("SELECT pg_cancel_backend({pid})")),
            "t"
        );
        // from when the cancel was answered, not when it was meant to be
        let sent = began.elapsed();
        let finished_first = answered(s);
        let msgs = read_until_ready(s);
        let took = began.elapsed();
        assert!(
            msgs.last().is_some_and(|m| m.ty == b'Z'),
            "`{sql}` did not answer within the read timeout"
        );
        // a success already waiting when the cancel was answered ran
        // faster than its calibration; one that arrives later ignored it
        if error(&msgs).is_none() && finished_first {
            let (msgs, again) = run(s, sql);
            assert_eq!(error(&msgs), None, "`{sql}`");
            full = again;
            continue;
        }
        assert_cut(
            sql,
            &msgs,
            took,
            sent,
            full,
            "canceling statement due to user request",
        );
        return full;
    }
    panic!("`{sql}` kept finishing before the cancel; the last run took {full:?}");
}

#[test]
fn pg_cancel_backend_stops_the_in_memory_loops() {
    let (_g, addr, mut s) = seeded();
    let pid = scalar(&mut s, "SELECT pg_backend_pid()");
    let mut other = open(&addr, "anyone");
    other
        .set_read_timeout(Some(Duration::from_secs(60)))
        .unwrap();
    let mut rows = ROWS;
    for template in SHAPES {
        let (sql, mut full) = full_run(&mut s, template, &mut rows);
        for tenths in CUTS {
            full = assert_cancel_cut(&mut s, &mut other, &pid, &sql, full, tenths);
        }
    }
    ok(&mut s, "SELECT count(*) FROM t");
}
