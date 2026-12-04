//! 9.2.0 — a follower's client sessions are read-only.
//!
//! SPG let a client write on a follower, and the write did not conflict with
//! the primary's transactions streamed to it: primary `BEGIN; UPDATE t SET
//! v = 1 WHERE id = 0; INSERT INTO k …` (k has no key, so its rows go out
//! before COMMIT), follower `UPDATE t SET v = v + 100 WHERE id = 0` answered
//! `UPDATE 1` at once, and after the primary committed the follower held
//! `0|100` where the primary held `0|1`.
//!
//! Measured on a PostgreSQL 18.6 standby (`pg_basebackup -R`): every write
//! fails as in a read-only transaction (25006), COPY FROM / VACUUM / ANALYZE /
//! LISTEN / NOTIFY / LOCK TABLE above ROW EXCLUSIVE fail `during recovery`
//! (25006), a read-write transaction cannot be asked for (0A000), and
//! `pg_is_in_recovery()`, `transaction_read_only` and `in_hot_standby` are on
//! while `default_transaction_read_only` stays off. MySQL 9.7.4 with
//! `super_read_only = 1` answers writes and `START TRANSACTION READ WRITE`
//! with 1290 and allows `SELECT … FOR SHARE`.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, q, unique_dir};

fn caught_up(dir: &Path) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let p = common::wal_log_bytes(&dir.join("p.wal")).len() as u64;
        let f = std::fs::read(dir.join("f.wal.applied_pos"))
            .ok()
            .and_then(|b| b.try_into().ok())
            .map_or(0, u64::from_le_bytes);
        if p > 0 && f >= p {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "follower applied through {f} of {p}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A primary with `t (id, v)`, a keyless `k` and a sequence, and a follower
/// that has applied them: (primary, follower, primary pgwire, follower
/// pgwire, follower mysqlwire, dir).
fn pair() -> (
    common::ChildGuard,
    common::ChildGuard,
    String,
    String,
    String,
    std::path::PathBuf,
) {
    let dir = unique_dir();
    let (p_raw, p_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .with_repl()
        .with_pgwire()
        .spawn();
    let primary = common::ChildGuard(p_raw);
    let p_pg = p_addrs.pgwire.expect("primary pgwire");
    let mut a = connect(&p_pg);
    ok(&mut a, "CREATE TABLE t (id int PRIMARY KEY, v int)");
    ok(&mut a, "INSERT INTO t VALUES (0, 0), (2, 2)");
    ok(&mut a, "CREATE TABLE k (x int)");
    ok(&mut a, "CREATE SEQUENCE sq");
    let (f_raw, f_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("f.db"))
        .arg("-")
        .arg_path(&dir.join("f.wal"))
        .env("SPG_FOLLOW_OF", p_addrs.repl.as_deref().expect("repl"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let follower = common::ChildGuard(f_raw);
    caught_up(&dir);
    let f_pg = f_addrs.pgwire.expect("follower pgwire");
    let f_my = f_addrs.mysqlwire.expect("follower mysqlwire");
    (primary, follower, p_pg, f_pg, f_my, dir)
}

fn refused(s: &mut TcpStream, sql: &str, want: &str) {
    assert_eq!(q(s, sql), Err(want.to_string()), "{sql}");
}

#[test]
fn a_follower_session_refuses_writes_as_a_hot_standby_does() {
    let (_p, _f, p_pg, f_pg, _f_my, dir) = pair();
    let mut s = connect(&f_pg);
    assert_eq!(ok(&mut s, "SELECT pg_is_in_recovery()"), ["t"]);
    assert_eq!(ok(&mut s, "SHOW transaction_read_only"), ["on"]);
    assert_eq!(ok(&mut s, "SHOW default_transaction_read_only"), ["off"]);
    assert_eq!(
        ok(
            &mut s,
            "SELECT current_setting('transaction_read_only'), current_setting('in_hot_standby')"
        ),
        ["on|on"]
    );
    let ro = |tag: &str| format!("25006 cannot execute {tag} in a read-only transaction");
    for (sql, tag) in [
        ("INSERT INTO t VALUES (5, 5)", "INSERT"),
        ("UPDATE t SET v = v + 100 WHERE id = 0", "UPDATE"),
        ("DELETE FROM t WHERE id = 2", "DELETE"),
        ("CREATE TABLE z (a int)", "CREATE TABLE"),
        ("CREATE TEMP TABLE tz (a int)", "CREATE TABLE"),
        ("DROP TABLE k", "DROP TABLE"),
        ("ALTER TABLE t ADD COLUMN w int", "ALTER TABLE"),
        ("TRUNCATE k", "TRUNCATE TABLE"),
        ("SELECT nextval('sq')", "nextval()"),
        ("SELECT setval('sq', 5)", "setval()"),
        (
            "SELECT * FROM t WHERE id = 0 FOR UPDATE",
            "SELECT FOR UPDATE",
        ),
        ("SELECT * FROM t WHERE id = 0 FOR SHARE", "SELECT FOR SHARE"),
        ("CREATE INDEX ON t (v)", "CREATE INDEX"),
        ("GRANT SELECT ON t TO PUBLIC", "GRANT"),
        ("CREATE ROLE r1", "CREATE ROLE"),
        ("DO $$ BEGIN INSERT INTO k VALUES (1); END $$", "INSERT"),
    ] {
        refused(&mut s, sql, &ro(tag));
    }
    ok(&mut s, "PREPARE p AS INSERT INTO k VALUES ($1)");
    refused(&mut s, "EXECUTE p(1)", &ro("INSERT"));
    let rec = |cmd: &str| format!("25006 cannot execute {cmd} during recovery");
    refused(&mut s, "COPY k FROM STDIN", &rec("COPY"));
    refused(&mut s, "VACUUM t", &rec("VACUUM"));
    refused(&mut s, "ANALYZE t", &rec("ANALYZE"));
    refused(&mut s, "LISTEN ch", &rec("LISTEN"));
    refused(&mut s, "NOTIFY ch", &rec("NOTIFY"));
    let rw = "0A000 cannot set transaction read-write mode during recovery";
    refused(&mut s, "BEGIN READ WRITE", rw);
    refused(&mut s, "SET transaction_read_only = off", rw);
    ok(&mut s, "BEGIN");
    assert_eq!(ok(&mut s, "SHOW transaction_read_only"), ["on"]);
    refused(&mut s, "SET TRANSACTION READ WRITE", rw);
    ok(&mut s, "ROLLBACK");
    for mode in ["ACCESS SHARE", "ROW EXCLUSIVE"] {
        ok(&mut s, "BEGIN");
        ok(&mut s, &format!("LOCK TABLE t IN {mode} MODE"));
        ok(&mut s, "COMMIT");
    }
    ok(&mut s, "BEGIN");
    refused(&mut s, "LOCK TABLE t IN SHARE MODE", &rec("LOCK TABLE"));
    ok(&mut s, "ROLLBACK");
    // the session default may be set, and changes nothing here
    ok(&mut s, "SET default_transaction_read_only = off");
    ok(
        &mut s,
        "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
    );
    assert_eq!(ok(&mut s, "SHOW transaction_read_only"), ["on"]);
    ok(&mut s, "BEGIN");
    refused(&mut s, "INSERT INTO k VALUES (1)", &ro("INSERT"));
    ok(&mut s, "ROLLBACK");
    assert_eq!(ok(&mut s, "SELECT pg_advisory_lock(1)"), [""]);
    assert_eq!(
        ok(&mut s, "SELECT id, v FROM t ORDER BY id"),
        ["0|0", "2|2"]
    );
    // the primary is not one
    let mut a = connect(&p_pg);
    assert_eq!(ok(&mut a, "SELECT pg_is_in_recovery()"), ["f"]);
    assert_eq!(ok(&mut a, "SHOW transaction_read_only"), ["off"]);
    drop(dir);
}

#[test]
fn a_follower_ends_where_its_primary_ends() {
    let (_p, _f, p_pg, f_pg, _f_my, dir) = pair();
    let mut a = connect(&p_pg);
    ok(&mut a, "BEGIN");
    ok(&mut a, "UPDATE t SET v = 1 WHERE id = 0");
    ok(&mut a, "INSERT INTO k VALUES (1)"); // the rows so far are streamed here
    caught_up(&dir);
    let mut b = connect(&f_pg);
    refused(
        &mut b,
        "UPDATE t SET v = v + 100 WHERE id = 0",
        "25006 cannot execute UPDATE in a read-only transaction",
    );
    ok(&mut a, "COMMIT");
    caught_up(&dir);
    let primary = ok(&mut a, "SELECT id, v FROM t ORDER BY id");
    assert_eq!(primary, ["0|1", "2|2"]);
    assert_eq!(ok(&mut b, "SELECT id, v FROM t ORDER BY id"), primary);
    assert_eq!(ok(&mut b, "SELECT x FROM k"), ["1"]);
}

fn my_packet(s: &mut TcpStream) -> Vec<u8> {
    let mut hdr = [0u8; 4];
    s.read_exact(&mut hdr).expect("mysql header");
    let len = usize::from(hdr[0]) | (usize::from(hdr[1]) << 8) | (usize::from(hdr[2]) << 16);
    let mut payload = vec![0u8; len];
    s.read_exact(&mut payload).expect("mysql payload");
    payload
}

fn my_send(s: &mut TcpStream, seq: u8, payload: &[u8]) {
    let len = payload.len() as u32;
    s.write_all(&[len as u8, (len >> 8) as u8, (len >> 16) as u8, seq])
        .unwrap();
    s.write_all(payload).unwrap();
}

fn my_connect(addr: &str) -> TcpStream {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    my_packet(&mut s);
    let caps: u32 = 0x0000_0200 | 0x0000_8000 | 0x0008_0000;
    let mut p = caps.to_le_bytes().to_vec();
    p.extend_from_slice(&16_777_215u32.to_le_bytes());
    p.push(0xff);
    p.extend_from_slice(&[0u8; 23]);
    p.extend_from_slice(b"anyone\0\0mysql_native_password\0");
    my_send(&mut s, 1, &p);
    assert_eq!(my_packet(&mut s)[0], 0x00, "auth");
    s
}

/// Rows of the first column, or the error as `errno (state) message`.
fn my_run(s: &mut TcpStream, sql: &str) -> Result<Vec<String>, String> {
    let mut p = vec![0x03];
    p.extend_from_slice(sql.as_bytes());
    my_send(s, 0, &p);
    let first = my_packet(s);
    match first[0] {
        0x00 => return Ok(Vec::new()),
        0xff => {
            let errno = u16::from_le_bytes([first[1], first[2]]);
            let state = String::from_utf8_lossy(&first[4..9]);
            let msg = String::from_utf8_lossy(&first[9..]);
            return Err(format!("{errno} ({state}) {msg}"));
        }
        _ => {}
    }
    for _ in 0..=first[0] {
        my_packet(s); // column definitions and their EOF
    }
    let mut rows = Vec::new();
    loop {
        let pkt = my_packet(s);
        if pkt[0] == 0xfe && pkt.len() < 9 {
            return Ok(rows);
        }
        let n = usize::from(pkt[0]);
        rows.push(String::from_utf8_lossy(&pkt[1..=n]).into_owned());
    }
}

#[test]
fn a_follower_refuses_mysql_writes_as_a_super_read_only_replica_does() {
    let (_p, _f, _p_pg, _f_pg, f_my, _dir) = pair();
    let mut m = my_connect(&f_my);
    let refusal = "1290 (HY000) The MySQL server is running with the --super-read-only option \
                   so it cannot execute this statement";
    assert_eq!(
        my_run(&mut m, "SELECT @@transaction_read_only"),
        Ok(vec!["0".into()])
    );
    for sql in [
        "INSERT INTO t VALUES (5, 5)",
        "UPDATE t SET v = v + 100 WHERE id = 0",
        "DELETE FROM t WHERE id = 2",
        "CREATE TABLE z (a int)",
        "DROP TABLE k",
        "SELECT v FROM t WHERE id = 0 FOR UPDATE",
        "START TRANSACTION READ WRITE",
    ] {
        assert_eq!(my_run(&mut m, sql), Err(refusal.to_string()), "{sql}");
    }
    assert_eq!(
        my_run(&mut m, "SELECT v FROM t WHERE id = 0 FOR SHARE"),
        Ok(vec!["0".into()])
    );
    my_run(&mut m, "BEGIN").unwrap();
    assert_eq!(
        my_run(&mut m, "UPDATE t SET v = 1 WHERE id = 0"),
        Err(refusal.to_string())
    );
    my_run(&mut m, "COMMIT").unwrap();
    my_run(&mut m, "SET SESSION transaction_read_only = 0").unwrap();
    assert_eq!(
        my_run(&mut m, "SELECT id FROM t ORDER BY id"),
        Ok(vec!["0".into(), "2".into()])
    );
}
