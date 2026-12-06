//! 9.2.0 — connections now run side by side; a crash must still recover
//! exactly what they were told was committed.
//!
//! Six clients run transactions that contend for the same rows (lock
//! waits), fail on purpose (a duplicate key, then COMMIT — which rolls
//! back), roll back to a savepoint, upsert, and interleave autocommit
//! writes. Every acknowledged outcome is counted by the client. The live
//! server must agree with the counts, and after `kill -9` and a restart
//! every table must read back byte for byte as it did live.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

const CLIENTS: usize = 6;
const TXS: usize = 60;

fn unique_dir() -> PathBuf {
    let nanos = crate::common::unique_nanos();
    let p = common::tmp_base().join(format!("spg-concurrent-recovery-920-{nanos}"));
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

/// Simple query: command tag and every row as `a|b|…`, or the error.
fn query(s: &mut TcpStream, sql: &str) -> Result<(String, Vec<String>), String> {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    let mut out = vec![b'Q'];
    out.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&b);
    s.write_all(&out).unwrap();
    let (mut rows, mut err, mut tag) = (Vec::new(), None, String::new());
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
            b'C' => tag = String::from_utf8_lossy(&body).trim_end_matches('\0').into(),
            b'E' => err = Some(String::from_utf8_lossy(&body).into_owned()),
            b'Z' => return err.map_or(Ok((tag, rows)), Err),
            _ => {}
        }
    }
}

fn q(s: &mut TcpStream, sql: &str) -> Result<Vec<String>, String> {
    query(s, sql).map(|(_, rows)| rows)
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

fn dump(s: &mut TcpStream) -> Vec<String> {
    let mut all = Vec::new();
    for (t, order) in [
        ("acct", "id"),
        ("log", "who, n"),
        ("hits", "k"),
        ("stats", "id"),
    ] {
        all.push(format!("-- {t}"));
        all.extend(ok(s, &format!("SELECT * FROM {t} ORDER BY {order}")));
    }
    all
}

/// What one client was told: committed transactions, and committed
/// autocommit increments.
#[derive(Default)]
struct Told {
    commits: usize,
    autocommits: usize,
}

fn client(addr: &str, who: usize) -> Told {
    let mut s = connect(addr);
    let mut told = Told::default();
    for i in 0..TXS {
        let acct = (who + i) % 4;
        ok(&mut s, "BEGIN");
        let update = format!("UPDATE acct SET bal = bal + 1 WHERE id = {acct}");
        assert_eq!(query(&mut s, &update).unwrap().0, "UPDATE 1", "{update}");
        ok(
            &mut s,
            &format!("INSERT INTO log VALUES ({who}, {i}, 'x{i}')"),
        );
        if i % 7 == 3 {
            ok(&mut s, "SAVEPOINT s");
            ok(
                &mut s,
                &format!("INSERT INTO log VALUES ({who}, {}, 'undone')", 1000 + i),
            );
            ok(&mut s, "ROLLBACK TO SAVEPOINT s");
        }
        ok(
            &mut s,
            &format!(
                "INSERT INTO hits VALUES ({}, 1) ON CONFLICT (k) DO UPDATE SET c = hits.c + 1",
                i % 5
            ),
        );
        let failed = i % 5 == 4;
        if failed {
            assert!(
                q(
                    &mut s,
                    &format!("INSERT INTO log VALUES ({who}, {i}, 'dup')")
                )
                .is_err()
            );
        }
        if let Ok((tag, _)) = query(&mut s, "COMMIT") {
            assert_eq!(tag, if failed { "ROLLBACK" } else { "COMMIT" });
            if tag == "COMMIT" {
                told.commits += 1;
            }
        }
        if i % 3 == 0
            && let Ok((tag, _)) = query(&mut s, "UPDATE stats SET n = n + 1 WHERE id = 1")
        {
            assert_eq!(tag, "UPDATE 1");
            told.autocommits += 1;
        }
    }
    told
}

#[test]
fn a_crash_recovers_exactly_what_concurrent_clients_were_told() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let mut child = common::ChildGuard(child);
    let mut s = connect(&addr);
    ok(&mut s, "SET synchronous_commit = on");
    ok(&mut s, "CREATE TABLE acct (id int PRIMARY KEY, bal int)");
    ok(
        &mut s,
        "INSERT INTO acct SELECT g, 0 FROM generate_series(0, 3) g",
    );
    ok(
        &mut s,
        "CREATE TABLE log (who int, n int, note text, PRIMARY KEY (who, n))",
    );
    ok(&mut s, "CREATE TABLE hits (k int PRIMARY KEY, c int)");
    ok(&mut s, "CREATE TABLE stats (id int PRIMARY KEY, n int)");
    ok(&mut s, "INSERT INTO stats VALUES (1, 0)");
    let workers: Vec<_> = (0..CLIENTS)
        .map(|who| {
            let addr = addr.clone();
            std::thread::spawn(move || client(&addr, who))
        })
        .collect();
    let told: Vec<Told> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    let commits: usize = told.iter().map(|t| t.commits).sum();
    let autocommits: usize = told.iter().map(|t| t.autocommits).sum();
    assert!(commits > 0 && autocommits > 0, "the clients did something");
    let check = |s: &mut TcpStream, when: &str| {
        assert_eq!(
            ok(s, "SELECT sum(bal) FROM acct"),
            [commits.to_string()],
            "{when}: balances"
        );
        assert_eq!(
            ok(s, "SELECT count(*) FROM log"),
            [commits.to_string()],
            "{when}: log rows"
        );
        assert_eq!(
            ok(s, "SELECT count(*) FROM log WHERE note <> 'x' || n"),
            ["0"],
            "{when}: undone rows"
        );
        assert_eq!(
            ok(s, "SELECT n FROM stats"),
            [autocommits.to_string()],
            "{when}: autocommits"
        );
    };
    check(&mut s, "live");
    let live = dump(&mut s);
    drop(s);
    child.0.kill().expect("kill -9");
    child.0.wait().expect("wait for the stopped server");
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addr);
    // the rows themselves first: a count alone does not say which went missing
    assert_eq!(dump(&mut s), live, "every table reads back as it did live");
    check(&mut s, "after kill -9");
}

/// 9.2.0 — READ COMMITTED writers of one row all succeed, in and out of
/// transactions, and none of their increments is lost.
///
/// A writer's snapshot can be taken while another transaction holds the
/// row, which then commits and lets go of its lock before the writer asks
/// for it: the lock is granted, and the row the snapshot sees carries the
/// committed stamp. That answered 40001, which PostgreSQL 18 never does at
/// READ COMMITTED; the writer now runs again under a new snapshot. Found
/// by the test above, about once in twenty runs; this one packs the race.
#[test]
fn read_committed_writers_of_one_row_all_succeed() {
    const WRITERS: usize = 8;
    const ROUNDS: usize = 150;
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addr);
    ok(&mut s, "CREATE TABLE hot (id int PRIMARY KEY, n int)");
    ok(&mut s, "INSERT INTO hot VALUES (1, 0), (2, 0)");
    let workers: Vec<_> = (0..WRITERS)
        .map(|w| {
            let addr = addr.clone();
            std::thread::spawn(move || {
                let mut s = connect(&addr);
                for i in 0..ROUNDS {
                    let in_tx = (w + i) % 2 == 0;
                    if in_tx {
                        ok(&mut s, "BEGIN");
                    }
                    ok(&mut s, "UPDATE hot SET n = n + 1 WHERE id = 1");
                    ok(
                        &mut s,
                        "INSERT INTO hot VALUES (2, 1) \
                         ON CONFLICT (id) DO UPDATE SET n = hot.n + 1",
                    );
                    if in_tx {
                        ok(&mut s, "COMMIT");
                    }
                }
            })
        })
        .collect();
    for w in workers {
        w.join().expect("every statement succeeded");
    }
    let total = (WRITERS * ROUNDS).to_string();
    assert_eq!(
        ok(&mut s, "SELECT n FROM hot ORDER BY id"),
        [total.clone(), total]
    );
}
