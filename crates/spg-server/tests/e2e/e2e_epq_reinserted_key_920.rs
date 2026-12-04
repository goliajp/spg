//! 9.2.0 — a READ COMMITTED statement that waited follows each row it
//! matched to that row's newest version, and only there.
//!
//! Session A deletes key 0 and inserts key 0 again in an open transaction;
//! session B runs `UPDATE g6_e1 SET v = v + 100` and waits for A's row; A
//! commits. PostgreSQL 18.6 answers `UPDATE 1` and ends `0:50 2:102`: the
//! row B waited on was deleted, and the row A inserted is a new row B's
//! snapshot never saw. SPG answered `UPDATE 2` and ended `0:150 2:102`,
//! because the run after the wait picked its rows by key. The same for
//! DELETE and SELECT … FOR UPDATE. A row that A updated, even to another
//! key, is still followed. Every expected answer below is PostgreSQL
//! 18.6's for the same interleaving.

use std::io::Write;
use std::net::TcpStream;
use std::time::Duration;

use crate::common;
use crate::e2e_table_locks_920::{connect, msg, ok, q, unique_dir};

/// A server with a log (rows written in place) or without one.
pub(crate) fn server(logged: bool) -> (common::ChildGuard, String) {
    let dir = unique_dir();
    let mut b = common::ServerBuilder::new().arg_path(&dir.join("d.spgdb"));
    if logged {
        b = b.arg("-").arg_path(&dir.join("d.wal"));
    }
    let (child, addrs) = b.with_pgwire().spawn();
    (common::ChildGuard(child), addrs.pgwire.expect("pgwire"))
}

/// One simple-query statement: its command tag and rows, or its error.
fn tagged(s: &mut TcpStream, sql: &str) -> Result<(String, Vec<String>), String> {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    let mut out = vec![b'Q'];
    out.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&b);
    s.write_all(&out).unwrap();
    let (mut tag, mut rows, mut err) = (String::new(), Vec::new(), None);
    loop {
        let (ty, body) = msg(s);
        match ty {
            b'C' => tag = String::from_utf8_lossy(&body[..body.len() - 1]).into_owned(),
            b'D' => {
                let n = u16::from_be_bytes([body[0], body[1]]) as usize;
                let (mut at, mut cells) = (2, Vec::new());
                for _ in 0..n {
                    let len =
                        i32::from_be_bytes([body[at], body[at + 1], body[at + 2], body[at + 3]]);
                    at += 4;
                    let len = len.max(0) as usize;
                    cells.push(String::from_utf8_lossy(&body[at..at + len]).into_owned());
                    at += len;
                }
                rows.push(cells.join("|"));
            }
            b'E' => err = Some(String::from_utf8_lossy(&body).replace('\0', " ")),
            b'Z' => return err.map_or(Ok((tag, rows)), Err),
            _ => {}
        }
    }
}

/// `setup` on a fresh connection; then A runs `a_writes` in an open
/// transaction, B runs `b_stmt` (inside BEGIN … COMMIT when `in_block`),
/// and once B is seen waiting for a lock A commits. Returns B's tag and
/// rows, and `look` afterwards.
pub(crate) fn interleave(
    addr: &str,
    setup: &[&str],
    a_writes: &[&str],
    b_stmt: &str,
    in_block: bool,
    look: &str,
) -> (Result<(String, Vec<String>), String>, Vec<String>) {
    let mut s = connect(addr);
    for sql in setup {
        ok(&mut s, sql);
    }
    let mut a = connect(addr);
    ok(&mut a, "BEGIN");
    for sql in a_writes {
        ok(&mut a, sql);
    }
    let mut b = connect(addr);
    let b_pid = ok(&mut b, "SELECT pg_backend_pid()").remove(0);
    // a statement that waits for good fails instead of hanging the test
    ok(&mut b, "SET statement_timeout = '30s'");
    if in_block {
        ok(&mut b, "BEGIN");
    }
    let b_stmt = b_stmt.to_string();
    let waiter = std::thread::spawn(move || {
        let r = tagged(&mut b, &b_stmt);
        if in_block {
            ok(&mut b, "COMMIT");
        }
        r
    });
    // a lock B waits for, not `wait_event_type = 'Lock'`: that one is
    // also shown while B only waits to enter the engine, before its first
    // run, and A's COMMIT landing then gave B a snapshot that saw it
    let is_waiting =
        format!("SELECT count(*) > 0 FROM pg_locks WHERE pid = {b_pid} AND NOT granted");
    let waited = common::wait_until(Duration::from_secs(30), || {
        q(&mut s, &is_waiting).is_ok_and(|r| r == ["t"])
    });
    ok(&mut a, "COMMIT");
    let r = waiter.join().unwrap();
    assert!(waited, "B never waited for A; B answered {r:?}");
    (r, ok(&mut s, look))
}

fn tag(t: &str, rows: &[&str]) -> Result<(String, Vec<String>), String> {
    Ok((t.to_string(), rows.iter().map(|r| r.to_string()).collect()))
}

#[test]
fn a_waiter_skips_a_deleted_row_and_follows_an_updated_one() {
    let setup = [
        "DROP TABLE IF EXISTS g6_e1",
        "CREATE TABLE g6_e1 (id int PRIMARY KEY, v int)",
        "INSERT INTO g6_e1 VALUES (0, 0), (2, 2)",
    ];
    let reinsert = [
        "DELETE FROM g6_e1 WHERE id = 0",
        "INSERT INTO g6_e1 VALUES (0, 50)",
    ];
    let update_all = "UPDATE g6_e1 SET v = v + 100";
    let for_update = "SELECT id, v FROM g6_e1 ORDER BY id FOR UPDATE";
    let cases: [(&[&str], &str, bool, _, &[&str]); 6] = [
        (
            &reinsert,
            update_all,
            false,
            tag("UPDATE 1", &[]),
            &["0|50", "2|102"],
        ),
        (
            &reinsert,
            "DELETE FROM g6_e1",
            false,
            tag("DELETE 1", &[]),
            &["0|50"],
        ),
        (
            &reinsert,
            for_update,
            true,
            tag("SELECT 1", &["2|2"]),
            &["0|50", "2|2"],
        ),
        (
            &["UPDATE g6_e1 SET id = 5 WHERE id = 0"],
            update_all,
            false,
            tag("UPDATE 2", &[]),
            &["2|102", "5|100"],
        ),
        (
            &[
                "UPDATE g6_e1 SET v = 7 WHERE id = 0",
                "UPDATE g6_e1 SET v = v + 1 WHERE id = 0",
            ],
            "UPDATE g6_e1 SET v = v + 100 WHERE v < 10",
            false,
            tag("UPDATE 2", &[]),
            &["0|108", "2|102"],
        ),
        (
            &[
                "UPDATE g6_e1 SET v = 7 WHERE id = 0",
                "DELETE FROM g6_e1 WHERE id = 0",
            ],
            update_all,
            false,
            tag("UPDATE 1", &[]),
            &["2|102"],
        ),
    ];
    for logged in [true, false] {
        let (_guard, addr) = server(logged);
        for (a_writes, b_stmt, in_block, want, after) in &cases {
            let look = "SELECT id, v FROM g6_e1 ORDER BY id";
            let (r, rows) = interleave(&addr, &setup, a_writes, b_stmt, *in_block, look);
            let what = format!("logged={logged} A={a_writes:?} B={b_stmt}");
            assert_eq!(&r, want, "{what}");
            assert_eq!(rows, *after, "{what}");
        }
    }
}
