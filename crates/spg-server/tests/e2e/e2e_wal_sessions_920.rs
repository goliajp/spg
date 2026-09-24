//! 9.2.0 — recovery replays each statement in its own session and its
//! own transaction.
//!
//! The WAL records SQL text, and recovery ran it on one session in file
//! order — which is the original execution only when one connection
//! wrote. Measured on the published 9.1.0 (and 9.0.0, 8.0.0), each with a
//! `kill -9` and a restart:
//!
//! * A: BEGIN; INSERT 1 — B: BEGIN; INSERT 2; ROLLBACK — A: COMMIT.
//!   Before the crash `1`; after it nothing: B's ROLLBACK, replayed,
//!   rolled back A's committed row.
//! * A: BEGIN; INSERT 1, never committed — B: BEGIN; INSERT 2; COMMIT.
//!   Before `2`; after `1 2`: B's COMMIT committed A's row.
//! * A: SET search_path = s1 — B: CREATE TABLE ts. Before `public.ts`;
//!   after `s1.ts`.
//!
//! Every test here compares what the clients were told before the crash
//! with what the restarted server answers.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(60);

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = common::tmp_base().join(format!("spg-wal-sessions-{tag}-{nanos}"));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn spawn(dir: &Path) -> (common::ChildGuard, String) {
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    (common::ChildGuard(raw), addrs.pgwire.expect("pgwire"))
}

fn crash(guard: common::ChildGuard) {
    let mut guard = guard;
    let _ = guard.0.kill(); // SIGKILL; the child may already be gone
    let _ = guard.0.wait(); // reap it before the restart reuses the dir
}

fn pg_msg(s: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut header = [0u8; 5];
    s.read_exact(&mut header).expect("pg header");
    let ty = header[0];
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let mut body = vec![0u8; len.saturating_sub(4)];
    if !body.is_empty() {
        s.read_exact(&mut body).expect("pg body");
    }
    (ty, body)
}

/// Connect with extra startup parameters (name, value).
fn connect(addr: &str, params: &[(&str, &str)]) -> TcpStream {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    let mut body = Vec::new();
    body.extend_from_slice(&196_608u32.to_be_bytes());
    body.extend_from_slice(b"user\0bench\0");
    for (k, v) in params {
        body.extend_from_slice(k.as_bytes());
        body.push(0);
        body.extend_from_slice(v.as_bytes());
        body.push(0);
    }
    body.push(0);
    let total = (body.len() + 4) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
    loop {
        if pg_msg(&mut s).0 == b'Z' {
            break;
        }
    }
    s
}

/// Run `sql`; every value of the first column, or the error.
fn query(s: &mut TcpStream, sql: &str) -> Result<Vec<String>, String> {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    let mut q: Vec<u8> = vec![b'Q'];
    q.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    q.extend_from_slice(&b);
    s.write_all(&q).unwrap();
    let mut rows = Vec::new();
    let mut err = None;
    loop {
        let (ty, body) = pg_msg(s);
        match ty {
            b'D' => {
                let len = i32::from_be_bytes([body[2], body[3], body[4], body[5]]);
                rows.push(if len < 0 {
                    String::from("NULL")
                } else {
                    String::from_utf8_lossy(&body[6..6 + len as usize]).into_owned()
                });
            }
            b'E' => err = Some(String::from_utf8_lossy(&body).into_owned()),
            b'Z' => break,
            _ => {}
        }
    }
    err.map_or(Ok(rows), Err)
}

fn ok(s: &mut TcpStream, sql: &str) {
    if let Err(e) = query(s, sql) {
        panic!("{sql}: {e}");
    }
}

fn ids(s: &mut TcpStream, sql: &str) -> String {
    query(s, sql)
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .join(" ")
}

#[test]
fn a_rollback_on_one_connection_does_not_undo_anothers_commit() {
    let dir = unique_dir("rollback");
    let (guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    let mut b = connect(&addr, &[]);
    ok(&mut a, "CREATE TABLE t (id INT)");
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    ok(&mut b, "BEGIN");
    ok(&mut b, "INSERT INTO t VALUES (2)");
    ok(&mut b, "ROLLBACK");
    ok(&mut b, "INSERT INTO t VALUES (3)");
    ok(&mut a, "COMMIT");
    assert_eq!(ids(&mut a, "SELECT id FROM t ORDER BY id"), "1 3");
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, "SELECT id FROM t ORDER BY id"), "1 3");
}

#[test]
fn an_uncommitted_transaction_stays_uncommitted_after_a_crash() {
    let dir = unique_dir("uncommitted");
    let (guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    let mut b = connect(&addr, &[]);
    ok(&mut a, "CREATE TABLE t (id INT)");
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    ok(&mut b, "BEGIN");
    ok(&mut b, "INSERT INTO t VALUES (2)");
    ok(&mut b, "COMMIT");
    assert_eq!(ids(&mut b, "SELECT id FROM t ORDER BY id"), "2");
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, "SELECT id FROM t ORDER BY id"), "2");
}

#[test]
fn one_connections_search_path_stays_its_own_through_recovery() {
    let dir = unique_dir("path");
    let (guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    let mut b = connect(&addr, &[]);
    ok(&mut a, "CREATE SCHEMA s1");
    ok(&mut a, "SET search_path = s1");
    ok(&mut a, "CREATE TABLE t (id INT)");
    ok(&mut b, "CREATE TABLE ts (id INT)");
    let listed = "SELECT table_schema || '.' || table_name FROM information_schema.tables \
                  WHERE table_name IN ('t', 'ts') ORDER BY 1";
    assert_eq!(ids(&mut b, listed), "public.ts s1.t");
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, listed), "public.ts s1.t");
}

#[test]
fn a_repeatable_read_transaction_replays_on_its_own_snapshot() {
    let dir = unique_dir("rr");
    let (guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    let mut b = connect(&addr, &[]);
    ok(&mut a, "CREATE TABLE t (id INT)");
    ok(&mut a, "CREATE TABLE seen (n BIGINT)");
    ok(&mut a, "BEGIN ISOLATION LEVEL REPEATABLE READ");
    assert_eq!(ids(&mut a, "SELECT count(*) FROM t"), "0");
    ok(&mut b, "INSERT INTO t VALUES (1)");
    ok(&mut a, "INSERT INTO seen SELECT count(*) FROM t");
    ok(&mut a, "COMMIT");
    assert_eq!(
        ids(&mut a, "SELECT n FROM seen"),
        "0",
        "A's snapshot predates B's row"
    );
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, "SELECT n FROM seen"), "0");
}

#[test]
fn a_time_zone_from_the_startup_packet_survives_recovery() {
    let dir = unique_dir("tz");
    let (guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[("TimeZone", "Asia/Tokyo")]);
    ok(&mut a, "CREATE TABLE ev (at TIMESTAMPTZ)");
    ok(
        &mut a,
        "INSERT INTO ev VALUES ('2026-01-01 10:00:00'::timestamptz)",
    );
    let epoch = "SELECT extract(epoch FROM at)::bigint FROM ev";
    let before = ids(&mut a, epoch);
    assert_eq!(before, "1767229200", "10:00 in Tokyo is 01:00 UTC");
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, epoch), before);
}

#[test]
fn a_transaction_a_crash_left_open_does_not_block_the_next_run() {
    let dir = unique_dir("runstart");
    let (guard, addr) = spawn(&dir);
    let mut idle = connect(&addr, &[]);
    ok(&mut idle, "CREATE TABLE t (id INT PRIMARY KEY, v INT)");
    ok(&mut idle, "INSERT INTO t VALUES (1, 0)");
    let mut a = connect(&addr, &[]);
    ok(&mut a, "BEGIN");
    ok(&mut a, "UPDATE t SET v = 1 WHERE id = 1");
    crash(guard);
    // The next run: its first connection takes the id the idle one had,
    // not A's, so only the run boundary can end A's transaction.
    let (guard, addr) = spawn(&dir);
    let mut b = connect(&addr, &[]);
    ok(&mut b, "UPDATE t SET v = 2 WHERE id = 1");
    assert_eq!(ids(&mut b, "SELECT v FROM t"), "2");
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, "SELECT v FROM t"), "2");
}

#[test]
fn a_client_that_leaves_mid_transaction_does_not_hold_up_later_writes() {
    let dir = unique_dir("leaves");
    let (guard, addr) = spawn(&dir);
    let mut b = connect(&addr, &[]);
    ok(&mut b, "CREATE TABLE t (id INT PRIMARY KEY, v INT)");
    ok(&mut b, "INSERT INTO t VALUES (1, 0)");
    {
        let mut a = connect(&addr, &[]);
        ok(&mut a, "BEGIN");
        ok(&mut a, "UPDATE t SET v = 1 WHERE id = 1");
    } // A's socket closes; the server rolls its transaction back
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while query(&mut b, "UPDATE t SET v = 2 WHERE id = 1").is_err() {
        assert!(
            std::time::Instant::now() < deadline,
            "A's row lock never went"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(ids(&mut b, "SELECT v FROM t"), "2");
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, "SELECT v FROM t"), "2");
}

#[test]
fn a_failed_commit_does_not_hold_up_later_writes() {
    let dir = unique_dir("failedcommit");
    let (guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    let mut b = connect(&addr, &[]);
    ok(&mut a, "CREATE TABLE t (id INT PRIMARY KEY, v INT)");
    ok(&mut a, "INSERT INTO t VALUES (1, 0)");
    ok(&mut a, "CREATE TABLE p (id INT PRIMARY KEY)");
    ok(
        &mut a,
        "CREATE TABLE c (pid INT REFERENCES p (id) DEFERRABLE INITIALLY DEFERRED)",
    );
    ok(&mut a, "BEGIN");
    ok(&mut a, "UPDATE t SET v = 1 WHERE id = 1");
    ok(&mut a, "INSERT INTO c VALUES (42)");
    assert!(
        query(&mut a, "COMMIT").is_err(),
        "the deferred key check fails the COMMIT"
    );
    ok(&mut b, "UPDATE t SET v = 2 WHERE id = 1");
    assert_eq!(ids(&mut b, "SELECT v FROM t"), "2");
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, "SELECT v FROM t"), "2");
}

/// Statements are logged in the order they ran. Two connections race
/// non-commuting updates of one row — one through the inline path
/// (`RETURNING`), one through the commit queue — and recovery must land
/// on the value the clients last saw.
#[test]
fn racing_updates_recover_to_the_value_they_ran_to() {
    let dir = unique_dir("race");
    let (guard, addr) = spawn(&dir);
    let mut setup = connect(&addr, &[]);
    ok(&mut setup, "CREATE TABLE t (id INT PRIMARY KEY, x BIGINT)");
    ok(&mut setup, "INSERT INTO t VALUES (1, 1)");
    let (a_addr, b_addr) = (addr.clone(), addr.clone());
    let a = std::thread::spawn(move || {
        let mut s = connect(&a_addr, &[]);
        for _ in 0..1000 {
            ok(
                &mut s,
                "UPDATE t SET x = (x * 3) % 1000003 WHERE id = 1 RETURNING x",
            );
        }
    });
    let b = std::thread::spawn(move || {
        let mut s = connect(&b_addr, &[]);
        for _ in 0..1000 {
            ok(&mut s, "UPDATE t SET x = x + 7 WHERE id = 1");
        }
    });
    a.join().expect("A");
    b.join().expect("B");
    let before = ids(&mut setup, "SELECT x FROM t");
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, "SELECT x FROM t"), before);
}

/// A COPY from a server file inside the client's transaction: its rows
/// commit with the transaction and survive recovery. Only COPY FROM STDIN
/// opened a deferred BEGIN in the log; from a file the rows sat in a
/// transaction the log never opened, and its COMMIT was skipped.
#[test]
fn copy_from_a_file_inside_a_transaction_survives_recovery() {
    let dir = unique_dir("copyfile");
    let data = dir.join("rows.csv");
    std::fs::write(&data, "1\n2\n3\n").unwrap();
    let (guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    ok(&mut a, "CREATE TABLE t (id INT)");
    ok(&mut a, "BEGIN");
    ok(
        &mut a,
        &format!("COPY t FROM '{}' WITH (FORMAT csv)", data.display()),
    );
    ok(&mut a, "COMMIT");
    assert_eq!(ids(&mut a, "SELECT id FROM t ORDER BY id"), "1 2 3");
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, "SELECT id FROM t ORDER BY id"), "1 2 3");
}

/// CHECKPOINT while another connection has a transaction open (even a
/// read-only one). It wrote a fresh snapshot, could not truncate the WAL,
/// and recorded a replay baseline of 0 — so recovery applied the whole
/// WAL again on top of a snapshot that already held it. Measured on the
/// published 9.1.0: `1 2` became `1 1 2 2`.
#[test]
fn a_checkpoint_during_an_open_transaction_does_not_double_the_rows() {
    let dir = unique_dir("checkpoint");
    let (guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    let mut b = connect(&addr, &[]);
    ok(&mut a, "CREATE TABLE t (id INT)");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    ok(&mut b, "BEGIN");
    ok(&mut b, "SELECT 1");
    ok(&mut a, "INSERT INTO t VALUES (2)");
    ok(&mut a, "CHECKPOINT");
    ok(&mut b, "ROLLBACK");
    assert_eq!(ids(&mut a, "SELECT id FROM t ORDER BY id"), "1 2");
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, "SELECT id FROM t ORDER BY id"), "1 2");
}

/// A session's settings outlive a checkpoint. The session's identity
/// record (its image: search path, time zone, ...) was written once, in
/// front of its first statement; a checkpoint cuts the log, and recovery
/// after it replayed the session's later statements in a default
/// session.
#[test]
fn a_sessions_search_path_survives_a_checkpoint_and_a_crash() {
    let dir = unique_dir("ckpt-path");
    let (guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    ok(&mut a, "CREATE SCHEMA s1");
    ok(&mut a, "CREATE TABLE public.t (id INT)");
    ok(&mut a, "CREATE TABLE s1.t (id INT)");
    ok(&mut a, "SET search_path = s1");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    ok(&mut a, "CHECKPOINT");
    ok(&mut a, "INSERT INTO t VALUES (2)");
    let listing =
        "SELECT 's1' || id FROM s1.t UNION ALL SELECT 'public' || id FROM public.t ORDER BY 1";
    assert_eq!(ids(&mut a, listing), "s11 s12");
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, listing), "s11 s12");
}

/// The admin a first start with `POSTGRES_PASSWORD` creates is saved in a
/// snapshot taken AFTER the WAL was replayed into it, and that snapshot
/// was recorded as covering none of the WAL: the next start replayed the
/// whole log on top of rows it already held.
#[test]
fn bootstrapping_an_admin_over_existing_data_does_not_double_it() {
    let dir = unique_dir("admin");
    let (guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    ok(&mut a, "CREATE TABLE t (id INT)");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    crash(guard);
    let (raw, _) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .env("POSTGRES_USER", "bench")
        .env("POSTGRES_PASSWORD", "pw")
        .with_pgwire()
        .spawn();
    crash(common::ChildGuard(raw));
    // The admin now exists; let the test's client in without a password.
    let hba = dir.join("hba.conf");
    std::fs::write(&hba, "host all all 127.0.0.1/32 trust\n").unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .env("SPG_HBA_FILE", hba.to_str().unwrap())
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut c = connect(&addrs.pgwire.expect("pgwire"), &[]);
    assert_eq!(ids(&mut c, "SELECT id FROM t ORDER BY id"), "1");
}

/// A checkpoint that dies at any step leaves a snapshot and a WAL that
/// recover to what was committed, once. It wrote the snapshot and then a
/// manifest saying the snapshot covered none of the WAL: dying in between
/// replayed the whole log on a snapshot that already held it.
#[test]
fn a_checkpoint_that_dies_at_any_step_recovers_every_row_once() {
    for step in 1..=3 {
        let dir = unique_dir(&format!("ckpt-dies-{step}"));
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .env("SPG_CHAOS_CHECKPOINT_EXIT_AFTER", step.to_string())
            .with_pgwire()
            .spawn();
        let mut guard = common::ChildGuard(raw);
        let mut a = connect(&addrs.pgwire.expect("pgwire"), &[]);
        ok(&mut a, "CREATE TABLE t (id INT)");
        ok(&mut a, "INSERT INTO t VALUES (1), (2)");
        // The server exits inside the checkpoint; the connection just ends.
        let mut q = b"CHECKPOINT\0".to_vec();
        let mut msg = vec![b'Q'];
        msg.extend_from_slice(&((q.len() + 4) as u32).to_be_bytes());
        msg.append(&mut q);
        a.write_all(&msg).unwrap();
        let mut sink = [0u8; 256];
        while matches!(a.read(&mut sink), Ok(n) if n > 0) {}
        let status = guard.0.wait().expect("the server exits");
        assert_eq!(status.code(), Some(86), "step {step}: the chaos exit ran");

        let (guard, addr) = spawn(&dir);
        let mut c = connect(&addr, &[]);
        assert_eq!(
            ids(&mut c, "SELECT count(*) FROM t"),
            "2",
            "step {step}: two rows"
        );
        assert_eq!(
            query(&mut c, "SELECT sum(id) FROM t").unwrap(),
            vec!["3".to_string()],
            "step {step}"
        );
        // Writes after that recovery are recovered too, however far past
        // the old WAL's length they go.
        for i in 3..=40 {
            ok(&mut c, &format!("INSERT INTO t VALUES ({i})"));
        }
        crash(guard);
        let (_guard, addr) = spawn(&dir);
        let mut d = connect(&addr, &[]);
        assert_eq!(ids(&mut d, "SELECT count(*) FROM t"), "40", "step {step}");
    }
}

/// A `SET` inside a transaction that rolls back is undone, as
/// PostgreSQL documents ("the effects of the SET command disappear when
/// the transaction is rolled back"); a `SET` inside one that commits
/// stays. Recovery and a follower reproduce the same.
#[test]
fn a_set_in_a_rolled_back_transaction_is_undone() {
    let dir = unique_dir("set-rollback");
    let (_guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    ok(&mut a, "SET search_path = s1");
    ok(&mut a, "BEGIN");
    ok(&mut a, "SET search_path = s2");
    ok(&mut a, "ROLLBACK");
    assert_eq!(ids(&mut a, "SHOW search_path"), "s1");
    ok(&mut a, "BEGIN");
    ok(&mut a, "SET search_path = s3");
    ok(&mut a, "COMMIT");
    assert_eq!(ids(&mut a, "SHOW search_path"), "s3");
}

/// A session that first writes to the log inside a transaction that
/// changed its search path describes itself as it stood before the
/// transaction: recovery's ROLLBACK then restores what the server's did.
/// It described itself as it stood at that record, so recovery rolled
/// back to the transaction's own search path and put the next write in
/// that schema.
#[test]
fn a_session_first_logged_inside_a_transaction_recovers_its_rollback() {
    let dir = unique_dir("first-in-tx");
    let (guard, addr) = spawn(&dir);
    let mut setup = connect(&addr, &[]);
    ok(&mut setup, "CREATE SCHEMA s2");
    ok(&mut setup, "CREATE TABLE public.t (id INT)");
    ok(&mut setup, "CREATE TABLE s2.t (id INT)");
    let mut a = connect(&addr, &[]);
    ok(&mut a, "BEGIN");
    ok(&mut a, "SET search_path = s2");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    ok(&mut a, "ROLLBACK");
    ok(&mut a, "INSERT INTO t VALUES (2)");
    let listing =
        "SELECT 's2' || id FROM s2.t UNION ALL SELECT 'public' || id FROM public.t ORDER BY 1";
    assert_eq!(ids(&mut a, listing), "public2");
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, listing), "public2");
}

/// `set_config` is `SET` in function form, and recovery has to know about
/// it the same way: a write after `SELECT set_config('search_path', 's1',
/// false)` recovers into s1.
#[test]
fn a_search_path_set_by_set_config_survives_recovery() {
    let dir = unique_dir("set-config");
    let (guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    ok(&mut a, "CREATE SCHEMA s1");
    ok(&mut a, "CREATE TABLE public.t (id INT)");
    ok(&mut a, "CREATE TABLE s1.t (id INT)");
    ok(&mut a, "SELECT set_config('search_path', 's1', false)");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    let listing =
        "SELECT 's1' || id FROM s1.t UNION ALL SELECT 'public' || id FROM public.t ORDER BY 1";
    assert_eq!(ids(&mut a, listing), "s11");
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, listing), "s11");
}

/// A sequence value handed out by `SELECT nextval(...)` is never handed
/// out again after a crash (PostgreSQL WAL-logs the sequence before it
/// answers). An id a client already used, given out twice, is a duplicate
/// key or two rows claiming one identity.
#[test]
fn a_sequence_value_is_not_handed_out_again_after_a_crash() {
    let dir = unique_dir("nextval");
    let (guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    ok(&mut a, "CREATE SEQUENCE s");
    for want in ["1", "2", "3"] {
        assert_eq!(ids(&mut a, "SELECT nextval('s')"), want);
    }
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    let next: i64 = ids(&mut c, "SELECT nextval('s')").parse().unwrap();
    assert!(
        next > 3,
        "nextval after the crash gave {next}, which was already handed out"
    );
}

/// A large object written through its functions survives a crash; the
/// calls answer rows, and a statement that answered rows was not logged.
#[test]
fn a_large_object_survives_a_crash() {
    let dir = unique_dir("lo");
    let (guard, addr) = spawn(&dir);
    let mut a = connect(&addr, &[]);
    let oid = ids(&mut a, "SELECT lo_from_bytea(0, 'hello'::bytea)");
    let read = format!("SELECT encode(lo_get({oid}), 'escape')");
    assert_eq!(ids(&mut a, &read), "hello");
    crash(guard);
    let (_guard, addr) = spawn(&dir);
    let mut c = connect(&addr, &[]);
    assert_eq!(ids(&mut c, &read), "hello");
}
