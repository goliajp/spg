//! 9.2.0 — what a PostgreSQL client's statement did with a MySQL zero date
//! is what recovery and a follower do with it. A RAISE argument was taken
//! in replay, so the handler that caught its 22008 never ran; and the
//! logged session did not say its client was PostgreSQL's, so after
//! `SET sql_mode` replay read the zero date that the statement had refused.

use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::common;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok};
use crate::e2e_table_locks_920::{connect, ok, q, unique_dir};

/// A primary with a log, its follower, a PostgreSQL and a MySQL client.
pub(crate) struct Pair {
    pub(crate) primary: common::ChildGuard,
    pub(crate) _follower: common::ChildGuard,
    pub(crate) pg: TcpStream,
    pub(crate) my: TcpStream,
    pub(crate) follower_pg: String,
    pub(crate) pg_addr: String,
}

pub(crate) fn primary(dir: &Path) -> (common::ChildGuard, common::ServerAddrs) {
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .with_repl()
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    (common::ChildGuard(child), addrs)
}

/// The follower starts before anything is written, so it replays the
/// whole log; `z` has row 1 ordinary and row 2 a zero date.
pub(crate) fn pair(dir: &Path) -> Pair {
    let (primary, addrs) = primary(dir);
    let (f, f_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("f.db"))
        .arg("-")
        .arg_path(&dir.join("f.wal"))
        .env("SPG_FOLLOW_OF", addrs.repl.as_ref().expect("repl").as_str())
        .with_pgwire()
        .spawn();
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "postgres");
    for sql in [
        "CREATE TABLE z (id int PRIMARY KEY, d date)",
        "SET sql_mode = ''",
        "INSERT INTO z VALUES (1, '2020-01-02'), (2, '0000-00-00')",
    ] {
        exec_ok(&mut my, sql);
    }
    let pg_addr = addrs.pgwire.expect("pg");
    Pair {
        primary,
        _follower: common::ChildGuard(f),
        pg: connect(&pg_addr),
        my,
        follower_pg: f_addrs.pgwire.expect("follower pg"),
        pg_addr,
    }
}

/// Wait until the follower has applied the primary's whole log; `false`
/// when it stopped short.
pub(crate) fn caught_up(dir: &Path) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let p = common::wal_log_bytes(&dir.join("p.wal")).len() as u64;
        let f = std::fs::read(dir.join("f.wal.applied_pos"))
            .ok()
            .and_then(|b| b.try_into().ok())
            .map_or(0, u64::from_le_bytes);
        if p > 0 && f >= p {
            return true;
        }
        if Instant::now() >= deadline {
            eprintln!("follower applied through {f} of {p} primary WAL bytes");
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What `sql` reads on the server at `addr`, its rows joined, or its error.
pub(crate) fn read(addr: &str, sql: &str) -> String {
    q(&mut connect(addr), sql).map_or_else(|e| e, |rows| rows.join(" "))
}

/// `kill -9` the primary and start it again from its log; the log still
/// holds `created`, so no checkpoint fell after it and recovery replays it.
pub(crate) fn crash_and_restart(dir: &Path, pair: &mut Pair, created: &str) -> TcpStream {
    let _ = pair.primary.0.kill();
    let _ = pair.primary.0.wait();
    let log = common::wal_log_bytes(&dir.join("p.wal"));
    assert!(
        log.windows(created.len()).any(|w| w == created.as_bytes()),
        "the log holds `{created}`: no checkpoint since"
    );
    let (guard, addrs) = primary(dir);
    pair.primary = guard;
    connect(&addrs.pgwire.expect("pg"))
}

const RAISED: &str = "DO $$ DECLARE r record; BEGIN SELECT id, d INTO r FROM z WHERE id = 2; \
    BEGIN RAISE NOTICE '%', r.d; EXCEPTION WHEN OTHERS THEN INSERT INTO log VALUES ('bad date'); \
    END; END $$";

const CAST: &str = "DO $$ BEGIN INSERT INTO t SELECT d::text FROM z WHERE id = 2; \
    EXCEPTION WHEN OTHERS THEN INSERT INTO t VALUES ('none'); END $$";

#[test]
fn a_raised_zero_date_replays_to_its_handler() {
    let dir = unique_dir();
    let mut p = pair(&dir);
    ok(&mut p.pg, "CREATE TABLE log (msg text)");
    ok(&mut p.pg, RAISED);
    let listing = "SELECT msg FROM log";
    assert_eq!(ok(&mut p.pg, listing), ["bad date"]);
    let up = caught_up(&dir);
    let follower = read(&p.follower_pg, listing);
    let mut pg = crash_and_restart(&dir, &mut p, "CREATE TABLE log");
    let recovery = ok(&mut pg, listing).join(" ");
    assert_eq!(
        (up, follower, recovery),
        (true, "bad date".into(), "bad date".into())
    );
}

#[test]
fn a_postgresql_client_with_a_sql_mode_replays_as_one() {
    let dir = unique_dir();
    let mut p = pair(&dir);
    ok(&mut p.pg, "CREATE TABLE t (v text)");
    // its session is logged after the SET
    ok(&mut p.pg, "SET sql_mode = ''");
    ok(&mut p.pg, CAST);
    // and here before it
    let mut other = connect(&p.pg_addr);
    ok(&mut other, "INSERT INTO t VALUES ('first')");
    ok(&mut other, "SET sql_mode = ''");
    ok(&mut other, CAST);
    let listing = "SELECT v FROM t ORDER BY v";
    let want = ["first", "none", "none"];
    assert_eq!(ok(&mut p.pg, listing), want);
    let up = caught_up(&dir);
    let follower = read(&p.follower_pg, listing);
    let mut pg = crash_and_restart(&dir, &mut p, "CREATE TABLE t");
    let recovery = ok(&mut pg, listing).join(" ");
    let want = want.join(" ");
    assert_eq!((up, follower, recovery), (true, want.clone(), want));
}

/// `(records, SESSION_OPEN records)` in the log at `path`.
fn records(path: &Path) -> (usize, usize) {
    let bytes = common::wal_log_bytes(path);
    let (mut at, mut all, mut opens) = (0, 0, 0);
    while let Some(head) = bytes.get(at..at + 4) {
        let raw = u32::from_le_bytes(head.try_into().unwrap());
        let v3 = raw & 0xC000_0000 == 0xC000_0000;
        let len = (raw & if v3 { 0x3FFF_FFFF } else { 0x7FFF_FFFF }) as usize;
        let header = if v3 {
            9
        } else if raw & 0x8000_0000 != 0 {
            8
        } else {
            4
        };
        all += 1;
        if v3 && bytes[at + 8] == 0x06 {
            opens += 1;
        }
        at += header + len;
    }
    (all, opens)
}

/// Marking a session as a PostgreSQL client's writes nothing to the log:
/// only a session's first write describes it, once.
#[test]
fn a_postgresql_client_that_only_reads_logs_nothing() {
    let dir = unique_dir();
    let (_guard, addrs) = primary(&dir);
    let addr = addrs.pgwire.expect("pg");
    let mut a = connect(&addr);
    ok(&mut a, "CREATE TABLE t (id int)");
    let wal = dir.join("p.wal");
    let before = records(&wal);
    let listed = "SELECT pid FROM pg_stat_activity ORDER BY pid";
    let alone = ok(&mut a, listed);
    for _ in 0..20 {
        let mut s = connect(&addr);
        assert_eq!(ok(&mut s, "SELECT count(*) FROM t"), ["0"]);
    }
    let mut seen = Vec::new();
    let all_gone = common::wait_until(Duration::from_secs(10), || {
        seen = ok(&mut a, listed);
        seen == alone
    });
    assert!(all_gone, "the readers disconnected: {seen:?}");
    assert_eq!(records(&wal), before, "readers log nothing");
    let mut b = connect(&addr);
    ok(&mut b, "INSERT INTO t VALUES (1)");
    ok(&mut b, "INSERT INTO t VALUES (2)");
    assert_eq!(records(&wal).1, before.1 + 1, "one SESSION_OPEN for b");
}
