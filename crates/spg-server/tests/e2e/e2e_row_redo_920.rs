//! 9.2.0 (S1) — a transaction is logged as the rows it committed.
//!
//! The log held statements and recovery ran them again, so a transaction
//! came back as whatever its statements computed the second time. A
//! transaction on tables whose rows can be named by key now logs nothing
//! until it commits, and then its rows; one that has to be logged as
//! statements after all (an update of a table without a key, a sequence)
//! logs its rows so far first and goes on as statements. Each shape here is checked
//! against what the live server answered, after a `kill -9`.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn unique_dir() -> PathBuf {
    let nanos = crate::common::unique_nanos();
    let p = common::tmp_base().join(format!("spg-row-redo-920-{nanos}"));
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

fn send(s: &mut TcpStream, ty: u8, body: &[u8]) {
    let mut out = vec![ty];
    out.extend_from_slice(&((body.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(body);
    s.write_all(&out).unwrap();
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

/// Simple query: every row as `a|b|…`, or the error. `copy` is sent as the
/// data of a COPY FROM STDIN the query starts.
fn q_with(s: &mut TcpStream, sql: &str, copy: &str) -> Result<Vec<String>, String> {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    send(s, b'Q', &b);
    let (mut rows, mut err) = (Vec::new(), None);
    loop {
        let (ty, body) = msg(s);
        match ty {
            b'G' => {
                send(s, b'd', copy.as_bytes());
                send(s, b'c', &[]);
            }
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
    q_with(s, sql, "").unwrap_or_else(|e| panic!("{sql}: {e}"))
}

/// Extended protocol: Parse / Bind / Execute / Sync.
fn ext(s: &mut TcpStream, sql: &str) {
    let mut p = vec![0u8];
    p.extend_from_slice(sql.as_bytes());
    p.extend_from_slice(&[0, 0, 0]);
    send(s, b'P', &p);
    send(s, b'B', &[0, 0, 0, 0, 0, 0, 0]);
    send(s, b'E', &[0, 0, 0, 0, 0]);
    send(s, b'S', &[]);
    let mut err = None;
    loop {
        let (ty, body) = msg(s);
        match ty {
            b'E' => err = Some(String::from_utf8_lossy(&body).into_owned()),
            b'Z' => break,
            _ => {}
        }
    }
    assert!(err.is_none(), "{sql}: {err:?}");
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

/// Kill the server, start it again on the same files, and answer `reads`.
fn after_a_crash(
    dir: &Path,
    mut child: std::process::Child,
    reads: &[&str],
) -> (Vec<Vec<String>>, common::ChildGuard) {
    child.kill().expect("kill -9");
    let _ = child.wait();
    let (child, addr) = spawn(dir);
    let guard = common::ChildGuard(child);
    let mut s = connect(&addr);
    (reads.iter().map(|r| ok(&mut s, r)).collect(), guard)
}

fn wal_holds(dir: &Path, needle: &str) -> bool {
    let wal = std::fs::read(dir.join("d.wal")).expect("the WAL file");
    wal.windows(needle.len()).any(|w| w == needle.as_bytes())
}

const SCHEMA: &str = "CREATE TABLE p (id int PRIMARY KEY, v text, t timestamptz, r float8, \
                      g uuid, u uuid)";
const VOLATILE: &str = "now(), random(), gen_random_uuid(), uuidv7()";

#[test]
fn a_transaction_on_keyed_tables_recovers_the_rows_it_committed() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    ok(&mut s, SCHEMA);
    ok(
        &mut s,
        "INSERT INTO p VALUES (1, 'one', NULL, 0, NULL, NULL), (2, 'two', NULL, 0, NULL, NULL)",
    );
    ok(&mut s, "BEGIN");
    ok(
        &mut s,
        &format!("/* s1-marker-a */ INSERT INTO p VALUES (3, 'three', {VOLATILE})"),
    );
    ok(&mut s, "SELECT pg_sleep(0.02)");
    ok(
        &mut s,
        "/* s1-marker-b */ UPDATE p SET t = clock_timestamp(), r = random() WHERE id = 1",
    );
    ok(&mut s, "DELETE FROM p WHERE id = 2");
    ok(&mut s, "COMMIT");
    ext(&mut s, "BEGIN");
    ext(
        &mut s,
        &format!("/* s1-marker-c */ INSERT INTO p VALUES (4, 'four', {VOLATILE})"),
    );
    ext(&mut s, "UPDATE p SET v = v || '!' WHERE id = 4");
    ext(&mut s, "COMMIT");
    ok(
        &mut s,
        &format!(
            "BEGIN; /* s1-marker-d */ INSERT INTO p VALUES (5, 'five', {VOLATILE}); \
             UPDATE p SET id = 50 WHERE id = 5; COMMIT;"
        ),
    );
    let live = ok(&mut s, "SELECT * FROM p ORDER BY id");
    assert_eq!(live.len(), 4, "{live:?}");
    drop(s);
    for marker in ["s1-marker-a", "s1-marker-b", "s1-marker-c", "s1-marker-d"] {
        assert!(
            !wal_holds(&dir, marker),
            "{marker}: a statement of a transaction logged as its rows reached the log"
        );
    }
    let (after, _guard) = after_a_crash(&dir, child, &["SELECT * FROM p ORDER BY id"]);
    assert_eq!(after[0], live);
}

#[test]
fn a_transaction_that_leaves_row_redo_recovers_its_rows_and_its_statements() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    ok(&mut s, SCHEMA);
    ok(&mut s, "CREATE TABLE k (x int, at timestamptz)");
    ok(&mut s, "INSERT INTO k VALUES (0, NULL)");
    ok(
        &mut s,
        "INSERT INTO p VALUES (1, 'one', NULL, 0, NULL, NULL)",
    );
    ok(&mut s, "BEGIN");
    ok(
        &mut s,
        "/* s1-marker-rows */ UPDATE p SET v = 'uno', r = random() WHERE id = 1",
    );
    // `k` has no key: a row it inserts needs none, but one it updates
    // cannot be named, so the transaction is logged as statements from
    // here — with the rows so far ahead of them.
    ok(
        &mut s,
        "/* s1-marker-rows2 */ INSERT INTO k VALUES (1, now())",
    );
    ok(
        &mut s,
        "/* s1-marker-text */ UPDATE k SET at = now() WHERE x = 0",
    );
    ok(&mut s, "UPDATE p SET v = v || '?' WHERE id = 1");
    ok(
        &mut s,
        &format!("INSERT INTO p VALUES (2, 'two', {VOLATILE})"),
    );
    ok(&mut s, "COMMIT");
    let reads = ["SELECT * FROM p ORDER BY id", "SELECT * FROM k"];
    let live: Vec<_> = reads.iter().map(|r| ok(&mut s, r)).collect();
    drop(s);
    assert!(!wal_holds(&dir, "s1-marker-rows"));
    assert!(!wal_holds(&dir, "s1-marker-rows2"));
    assert!(
        wal_holds(&dir, "s1-marker-text"),
        "a transaction that left row redo is logged as its statements"
    );
    let (after, _guard) = after_a_crash(&dir, child, &reads);
    assert_eq!(after, live);
}

/// A COPY inside a transaction logged as its rows: the COPY rows are
/// logged once, with the rest, in the order they were written — here the
/// COPY re-inserts a key the transaction deleted just before, which only
/// replays if the delete comes first.
#[test]
fn a_copy_inside_a_row_redo_transaction_recovers_in_order() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    ok(&mut s, SCHEMA);
    ok(&mut s, "INSERT INTO p (id, v) VALUES (2, 'old')");
    ok(&mut s, "BEGIN");
    ok(&mut s, "INSERT INTO p (id, v) VALUES (1, 'before')");
    ok(&mut s, "DELETE FROM p WHERE id = 2");
    q_with(
        &mut s,
        "COPY p (id, v) FROM STDIN",
        "2\tcopied\n3\tcopied\n",
    )
    .expect("COPY FROM STDIN");
    ok(&mut s, "UPDATE p SET v = 'after' WHERE id = 3");
    ok(&mut s, "COMMIT");
    let live = ok(&mut s, "SELECT id, v FROM p ORDER BY id");
    assert_eq!(live, ["1|before", "2|copied", "3|after"]);
    drop(s);
    let (after, _guard) = after_a_crash(&dir, child, &["SELECT id, v FROM p ORDER BY id"]);
    assert_eq!(after[0], live);
}

/// A transaction that rolls back, and one that wrote nothing, leave
/// nothing behind — and write nothing.
#[test]
fn a_rolled_back_row_redo_transaction_leaves_nothing() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    ok(&mut s, SCHEMA);
    ok(&mut s, "BEGIN");
    ok(
        &mut s,
        "/* s1-marker-gone */ INSERT INTO p (id, v) VALUES (1, 'gone')",
    );
    ok(&mut s, "ROLLBACK");
    ok(&mut s, "BEGIN");
    ok(&mut s, "SELECT * FROM p");
    ok(&mut s, "COMMIT");
    drop(s);
    assert!(!wal_holds(&dir, "s1-marker-gone"));
    assert!(
        !wal_holds(&dir, "gone"),
        "a rolled-back row reached the log"
    );
    let (after, _guard) = after_a_crash(&dir, child, &["SELECT count(*) FROM p"]);
    assert_eq!(after[0], ["0"]);
}

/// 9.2.0 (S2) — a statement outside a transaction that writes only rows a
/// log reader can name is logged as them, an insert into a table without a
/// key included; an update of one is logged as its text, as before.
#[test]
fn an_autocommit_write_is_logged_as_its_rows() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    ok(&mut s, SCHEMA);
    ok(&mut s, "CREATE TABLE k (x int, at timestamptz)");
    ok(
        &mut s,
        &format!("/* s2-marker-a */ INSERT INTO p VALUES (1, 'one', {VOLATILE})"),
    );
    ok(
        &mut s,
        &format!("INSERT INTO p VALUES (2, 'two', {VOLATILE})"),
    );
    ok(
        &mut s,
        "/* s2-marker-b */ UPDATE p SET r = random(), t = clock_timestamp() WHERE id = 1",
    );
    ok(&mut s, "/* s2-marker-c */ DELETE FROM p WHERE id = 2");
    ok(&mut s, "UPDATE p SET v = 'none' WHERE id = 99");
    ext(
        &mut s,
        &format!("/* s2-marker-d */ INSERT INTO p VALUES (3, 'three', {VOLATILE})"),
    );
    ext(
        &mut s,
        "/* s2-marker-e */ UPDATE p SET id = 30 WHERE id = 3",
    );
    // A session with a statement timeout runs its writes outside the
    // commit queue, on the extended protocol's own path.
    ok(&mut s, "SET statement_timeout = '30s'");
    ext(
        &mut s,
        &format!("/* s2-marker-f */ INSERT INTO p VALUES (4, 'four', {VOLATILE})"),
    );
    // Two statements on this path: each must hand over its own rows only.
    ext(
        &mut s,
        "/* s2-marker-g */ UPDATE p SET id = 40, v = 'forty' WHERE id = 4",
    );
    ok(&mut s, "RESET statement_timeout");
    ok(&mut s, "/* s2-marker-h */ INSERT INTO k VALUES (1, now())");
    ok(
        &mut s,
        "/* s2-marker-text */ UPDATE k SET at = now() WHERE x = 1",
    );
    let reads = ["SELECT * FROM p ORDER BY id", "SELECT * FROM k"];
    let live: Vec<_> = reads.iter().map(|r| ok(&mut s, r)).collect();
    assert_eq!(live[0].len(), 3, "{live:?}");
    drop(s);
    for marker in [
        "s2-marker-a",
        "s2-marker-b",
        "s2-marker-c",
        "s2-marker-d",
        "s2-marker-e",
        "s2-marker-f",
        "s2-marker-g",
        "s2-marker-h",
    ] {
        assert!(!wal_holds(&dir, marker), "{marker}: logged as text");
    }
    assert!(
        wal_holds(&dir, "s2-marker-text"),
        "a keyless table's update is logged as text"
    );
    let (after, _guard) = after_a_crash(&dir, child, &reads);
    assert_eq!(after, live);
}

/// DDL inside a transaction logged as its rows: the rows so far, a keyless
/// table's inserts among them, go in ahead of the DDL and commit with it;
/// a transaction that rolls back after its DDL leaves none of them.
#[test]
fn a_row_redo_transaction_that_runs_ddl_recovers_its_rows() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    ok(&mut s, SCHEMA);
    ok(&mut s, "CREATE TABLE k (x int, at timestamptz)");
    for (n, end) in [(1, "COMMIT"), (2, "ROLLBACK"), (3, "COMMIT")] {
        ok(&mut s, "BEGIN");
        ok(&mut s, &format!("INSERT INTO k VALUES ({n}, now())"));
        ok(
            &mut s,
            &format!("INSERT INTO p VALUES ({n}, 'v', {VOLATILE})"),
        );
        ok(&mut s, &format!("CREATE TABLE made{n} (a int)"));
        ok(&mut s, &format!("INSERT INTO made{n} VALUES ({n})"));
        ok(&mut s, &format!("INSERT INTO k VALUES ({}, now())", n * 10));
        ok(&mut s, end);
    }
    let reads = [
        "SELECT * FROM k ORDER BY x",
        "SELECT * FROM p ORDER BY id",
        "SELECT string_agg(relname::text, ',' ORDER BY relname) FROM pg_class \
         WHERE relname LIKE 'made%'",
        "SELECT * FROM made1, made3",
    ];
    let live: Vec<_> = reads.iter().map(|r| ok(&mut s, r)).collect();
    assert_eq!(live[0].len(), 4, "{live:?}");
    assert_eq!(live[2], ["made1,made3"]);
    drop(s);
    let (after, _guard) = after_a_crash(&dir, child, &reads);
    assert_eq!(after, live);
}
