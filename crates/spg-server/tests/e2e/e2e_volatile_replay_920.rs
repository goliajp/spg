//! 9.2.0 — what a statement drew from the clock and the random generator
//! reads back the same after a crash.
//!
//! Recovery replays statements from their text, so each record carries the
//! readings its statement ran under. Measured before this: autocommit rows
//! came back intact, but inside a transaction `now()` moved (by the gap
//! between BEGIN and the statement), a whole transaction sent as one
//! message came back with `now()` half a second later and new `random()` /
//! `gen_random_uuid()` values, and every `uuidv7()` was minted again.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn unique_dir() -> PathBuf {
    let nanos = crate::common::unique_nanos();
    let p = common::tmp_base().join(format!("spg-volatile-replay-920-{nanos}"));
    std::fs::create_dir_all(&p).unwrap();
    p
}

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

/// Simple query: every row as `a|b|…`, or the error.
fn q(s: &mut TcpStream, sql: &str) -> Result<Vec<String>, String> {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    let mut out = vec![b'Q'];
    out.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&b);
    s.write_all(&out).unwrap();
    let (mut rows, mut err) = (Vec::new(), None);
    loop {
        let (ty, body) = msg(s);
        match ty {
            b'D' => {
                let n = u16::from_be_bytes([body[0], body[1]]) as usize;
                let (mut at, mut cells) = (2, Vec::with_capacity(n));
                for _ in 0..n {
                    let len =
                        i32::from_be_bytes([body[at], body[at + 1], body[at + 2], body[at + 3]]);
                    at += 4;
                    if len < 0 {
                        cells.push("NULL".to_string());
                    } else {
                        let len = len as usize;
                        cells.push(String::from_utf8_lossy(&body[at..at + len]).into_owned());
                        at += len;
                    }
                }
                rows.push(cells.join("|"));
            }
            b'E' => err = Some(String::from_utf8_lossy(&body).into_owned()),
            b'Z' => return err.map_or(Ok(rows), Err),
            _ => {}
        }
    }
}

fn ok(s: &mut TcpStream, sql: &str) -> Vec<String> {
    q(s, sql).unwrap_or_else(|e| panic!("{sql}: {e}"))
}

fn spawn(dir: &Path) -> (std::process::Child, String) {
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    (child, addrs.pgwire.expect("pgwire"))
}

const ROW: &str = "now(), random(), gen_random_uuid(), uuidv7(), uuidv7()";

/// Extended protocol: Parse / Bind / Execute / Sync.
fn ext(s: &mut TcpStream, sql: &str) {
    let frame = |out: &mut Vec<u8>, ty: u8, body: &[u8]| {
        out.push(ty);
        out.extend_from_slice(&((body.len() + 4) as u32).to_be_bytes());
        out.extend_from_slice(body);
    };
    let mut p = vec![0u8];
    p.extend_from_slice(sql.as_bytes());
    p.extend_from_slice(&[0, 0, 0]);
    let mut out = Vec::new();
    frame(&mut out, b'P', &p);
    frame(&mut out, b'B', &[0, 0, 0, 0, 0, 0, 0]);
    frame(&mut out, b'E', &[0, 0, 0, 0, 0]);
    frame(&mut out, b'S', &[]);
    s.write_all(&out).unwrap();
    while msg(s).0 != b'Z' {}
}

#[test]
fn clock_and_random_readings_survive_a_crash() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    ok(
        &mut s,
        "CREATE TABLE v (n int, t timestamptz, r float8, g uuid, u1 uuid, u2 uuid)",
    );
    ok(&mut s, &format!("INSERT INTO v VALUES (1, {ROW})"));
    ok(&mut s, "BEGIN");
    ok(&mut s, &format!("INSERT INTO v VALUES (2, {ROW})"));
    ok(&mut s, "SELECT pg_sleep(0.02)");
    ok(&mut s, &format!("INSERT INTO v VALUES (3, {ROW})"));
    ok(&mut s, "COMMIT");
    ok(
        &mut s,
        &format!(
            "BEGIN; INSERT INTO v VALUES (4, {ROW}); INSERT INTO v VALUES (5, {ROW}); COMMIT;"
        ),
    );
    ext(&mut s, &format!("INSERT INTO v VALUES (6, {ROW})"));
    ext(&mut s, "BEGIN");
    ext(&mut s, &format!("INSERT INTO v VALUES (7, {ROW})"));
    ext(&mut s, "COMMIT");
    let live = ok(&mut s, "SELECT * FROM v ORDER BY n");
    assert_eq!(live.len(), 7, "{live:?}");
    drop(s);
    child.kill().expect("kill -9");
    let _ = child.wait();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addr);
    assert_eq!(ok(&mut s, "SELECT * FROM v ORDER BY n"), live);
}

/// Clock and random defaults beside a source that draws too: the defaults
/// that move into the source and the ones read after it come back from
/// the log as they were written.
#[test]
fn insert_select_clock_defaults_survive_a_crash() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    ok(
        &mut s,
        "CREATE TABLE t (id serial PRIMARY KEY, created_at timestamptz DEFAULT now(), \
         r float8 DEFAULT random(), w timestamptz DEFAULT clock_timestamp(), \
         d timestamptz DEFAULT now() + interval '1 second' * random(), note text)",
    );
    let insert = "INSERT INTO t (note) SELECT random()::text || ' ' || clock_timestamp()::text \
                  FROM generate_series(1,5)";
    ok(&mut s, insert);
    ext(&mut s, insert);
    let select = "SELECT id, created_at::text, r::text, w::text, d::text, note FROM t ORDER BY id";
    let live = ok(&mut s, select);
    assert_eq!(live.len(), 10, "{live:?}");
    drop(s);
    child.kill().expect("kill -9");
    let _ = child.wait();
    std::thread::sleep(std::time::Duration::from_millis(50));
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addr);
    assert_eq!(ok(&mut s, select), live);
}

/// Inside a transaction `now()` is the transaction's start, however the
/// statement arrives: a statement parsed after BEGIN read the moment it
/// was PARSED (measured: the stored value sat between BEGIN and the
/// Execute, and the log replayed it as the transaction's start instead).
#[test]
fn an_extended_statement_in_a_transaction_reads_the_transactions_now() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addr);
    ok(&mut s, "CREATE TABLE w (t timestamptz)");
    ok(&mut s, "BEGIN");
    ok(&mut s, "SELECT pg_sleep(0.03)");
    ext(&mut s, "INSERT INTO w VALUES (now())");
    let same = ok(&mut s, "SELECT t = now() FROM w");
    ok(&mut s, "COMMIT");
    assert_eq!(same, ["t"], "the stored now() is the transaction's");
}
