//! 9.2.0 — table-level locks.
//!
//! SPG had none. A DDL statement ran as soon as it had the database to
//! itself, between another transaction's writes and that transaction's
//! COMMIT, and the log then held the COMMIT's rows after the DDL that
//! changed their table. Measured against PostgreSQL 18 on the same host:
//! PG's DDL waited for the open transaction in every case; SPG's did not,
//! and `ALTER COLUMN … TYPE bigint` beside a transaction that went on to
//! commit lost that transaction at the next recovery.
//!
//! Whether a statement waited is judged by order, not by a clock
//! threshold: the holder notes the moment just before it ends its
//! transaction, and a statement that waited for it finishes after that
//! moment; one that did not finishes before it.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(crate) fn unique_dir() -> PathBuf {
    let nanos = crate::common::unique_nanos();
    let p = common::tmp_base().join(format!("spg-table-locks-920-{nanos}"));
    std::fs::create_dir_all(&p).unwrap();
    p
}

pub(crate) fn msg(s: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut h = [0u8; 5];
    s.read_exact(&mut h).expect("pg header");
    let len = u32::from_be_bytes([h[1], h[2], h[3], h[4]]) as usize;
    let mut body = vec![0u8; len.saturating_sub(4)];
    if !body.is_empty() {
        s.read_exact(&mut body).expect("pg body");
    }
    (h[0], body)
}

pub(crate) fn connect(addr: &str) -> TcpStream {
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

/// Simple query: every row as `a|b|…`, or the error as `CODE message`.
pub(crate) fn q(s: &mut TcpStream, sql: &str) -> Result<Vec<String>, String> {
    q_full(s, sql).map_err(|(e, _)| e)
}

/// The error a statement raises, as `CODE message`, and its DETAIL.
pub(crate) fn err_detail(s: &mut TcpStream, sql: &str) -> (String, String) {
    q_full(s, sql).expect_err(sql)
}

pub(crate) fn q_full(s: &mut TcpStream, sql: &str) -> Result<Vec<String>, (String, String)> {
    let mut b = sql.as_bytes().to_vec();
    b.push(0);
    let mut out = vec![b'Q'];
    out.extend_from_slice(&((b.len() + 4) as u32).to_be_bytes());
    out.extend_from_slice(&b);
    s.write_all(&out).unwrap();
    read_reply(s)
}

/// The rows up to ReadyForQuery as `a|b|…`, or the error as `CODE message`
/// and its DETAIL.
pub(crate) fn read_reply(s: &mut TcpStream) -> Result<Vec<String>, (String, String)> {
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
            b'E' => {
                let (mut code, mut text, mut detail) =
                    (String::new(), String::new(), String::new());
                for field in body.split(|b| *b == 0) {
                    let value = || String::from_utf8_lossy(&field[1..]).into_owned();
                    match field.first() {
                        Some(b'C') => code = value(),
                        Some(b'M') => text = value(),
                        Some(b'D') => detail = value(),
                        _ => {}
                    }
                }
                err = Some((format!("{code} {text}"), detail));
            }
            b'Z' => return err.map_or(Ok(rows), Err),
            _ => {}
        }
    }
}

pub(crate) fn ok(s: &mut TcpStream, sql: &str) -> Vec<String> {
    q(s, sql).unwrap_or_else(|e| panic!("{sql}: {e}"))
}

pub(crate) fn spawn(dir: &Path) -> (std::process::Child, String) {
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    (child, addrs.pgwire.expect("pgwire"))
}

/// Session A runs `hold` in a transaction and keeps it open; once that
/// has returned, session B runs `other`. A ends its transaction with
/// `end` after `hold_for`. Returns B's answer and whether B finished
/// after A began to end (so: waited for it).
fn beside(
    addr: &str,
    hold: &[&str],
    other: &str,
    end: &str,
    hold_for: Duration,
) -> (Result<Vec<String>, String>, bool) {
    let mut a = connect(addr);
    ok(&mut a, "BEGIN");
    for sql in hold {
        ok(&mut a, sql);
    }
    let addr_b = addr.to_string();
    let other = other.to_string();
    let b = std::thread::spawn(move || {
        let mut s = connect(&addr_b);
        let r = q(&mut s, &other);
        (r, Instant::now())
    });
    std::thread::sleep(hold_for);
    let ending = Instant::now();
    ok(&mut a, end);
    let (r, finished) = b.join().unwrap();
    (r, finished >= ending)
}

const HOLD: Duration = Duration::from_millis(1500);

fn fresh_table(addr: &str) {
    let mut s = connect(addr);
    ok(&mut s, "DROP TABLE IF EXISTS t");
    ok(&mut s, "CREATE TABLE t (id int PRIMARY KEY, v int)");
    ok(&mut s, "INSERT INTO t VALUES (0, 0)");
}

/// The defect that started this: the DDL waits for the transaction, and
/// the transaction's commit survives a crash.
#[test]
fn a_column_type_change_waits_for_a_writer_and_its_commit_survives_a_crash() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    fresh_table(&addr);
    let (r, waited) = beside(
        &addr,
        &[
            "INSERT INTO t VALUES (1, 1)",
            "UPDATE t SET v = 5 WHERE id = 0",
        ],
        "ALTER TABLE t ALTER COLUMN v TYPE bigint",
        "COMMIT",
        HOLD,
    );
    r.expect("the ALTER runs once the writer is done");
    assert!(waited, "the ALTER waited for the writer");
    let mut s = connect(&addr);
    let live = ok(&mut s, "SELECT id, v FROM t ORDER BY id");
    assert_eq!(live, ["0|5", "1|1"]);
    drop(s);
    child.kill().expect("kill -9");
    let _ = child.wait();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addr);
    assert_eq!(ok(&mut s, "SELECT id, v FROM t ORDER BY id"), live);
}

/// A reader holds its table to the end of its transaction; a DDL waits
/// for it, and a reader arriving after the waiting DDL waits behind it.
#[test]
fn a_reader_holds_back_ddl_and_a_waiting_ddl_holds_back_later_readers() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    fresh_table(&addr);
    let mut a = connect(&addr);
    ok(&mut a, "BEGIN");
    ok(&mut a, "SELECT count(*) FROM t");
    let addr_b = addr.clone();
    let ddl = std::thread::spawn(move || {
        let mut s = connect(&addr_b);
        let r = q(&mut s, "ALTER TABLE t ADD COLUMN x int");
        (r, Instant::now())
    });
    std::thread::sleep(Duration::from_millis(400));
    let addr_c = addr.clone();
    let reader = std::thread::spawn(move || {
        let mut s = connect(&addr_c);
        let r = q(&mut s, "SELECT count(*) FROM t");
        (r, Instant::now())
    });
    std::thread::sleep(HOLD);
    let ending = Instant::now();
    ok(&mut a, "COMMIT");
    let (d, d_at) = ddl.join().unwrap();
    let (r, r_at) = reader.join().unwrap();
    d.expect("the ALTER runs");
    assert_eq!(r.expect("the reader runs"), ["1"]);
    assert!(d_at >= ending, "the ALTER waited for the reader");
    assert!(r_at >= ending, "the later reader waited behind the ALTER");
}

/// CREATE INDEX (SHARE) waits for a writer and not for a reader.
#[test]
fn create_index_waits_for_writers_not_readers() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    fresh_table(&addr);
    let (r, waited) = beside(
        &addr,
        &["INSERT INTO t VALUES (1, 1)"],
        "CREATE INDEX ti ON t (v)",
        "COMMIT",
        HOLD,
    );
    r.expect("CREATE INDEX beside a writer");
    assert!(waited, "CREATE INDEX waited for the writer");
    let (r, waited) = beside(
        &addr,
        &["SELECT count(*) FROM t"],
        "CREATE INDEX ti2 ON t (v)",
        "COMMIT",
        HOLD,
    );
    r.expect("CREATE INDEX beside a reader");
    assert!(!waited, "CREATE INDEX did not wait for a reader");
}

/// `LOCK TABLE … IN SHARE MODE` holds back writers and lets readers in;
/// the default mode holds back readers too.
#[test]
fn lock_table_modes_hold_back_what_they_conflict_with() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    fresh_table(&addr);
    let (r, waited) = beside(
        &addr,
        &["LOCK TABLE t IN SHARE MODE"],
        "INSERT INTO t VALUES (2, 2)",
        "COMMIT",
        HOLD,
    );
    r.expect("the INSERT runs after");
    assert!(waited, "SHARE held back a writer");
    let (r, waited) = beside(
        &addr,
        &["LOCK TABLE t IN SHARE MODE"],
        "SELECT count(*) FROM t",
        "COMMIT",
        HOLD,
    );
    assert_eq!(r.expect("the reader runs"), ["2"]);
    assert!(!waited, "SHARE let a reader in");
    let (r, waited) = beside(
        &addr,
        &["LOCK TABLE t"],
        "SELECT count(*) FROM t",
        "ROLLBACK",
        HOLD,
    );
    assert_eq!(r.expect("the reader runs"), ["2"]);
    assert!(waited, "ACCESS EXCLUSIVE held back a reader");
}

/// PostgreSQL 18's answers, measured: NOWAIT on a conflicting lock is
/// 55P03, and LOCK TABLE outside a transaction block is 25P01.
#[test]
fn lock_table_nowait_and_outside_a_transaction_answer_as_pg() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    fresh_table(&addr);
    let mut a = connect(&addr);
    ok(&mut a, "BEGIN");
    ok(&mut a, "LOCK TABLE t IN ROW EXCLUSIVE MODE");
    let mut b = connect(&addr);
    ok(&mut b, "BEGIN");
    assert_eq!(
        q(&mut b, "LOCK TABLE t IN SHARE MODE NOWAIT").unwrap_err(),
        "55P03 could not obtain lock on relation \"t\""
    );
    ok(&mut b, "ROLLBACK");
    ok(&mut a, "COMMIT");
    assert_eq!(
        q(&mut b, "LOCK TABLE t").unwrap_err(),
        "25P01 LOCK TABLE can only be used in transaction blocks"
    );
}

/// PostgreSQL 18, measured: a read-only transaction may take any mode, and
/// a mode spelled wrong is refused at the first word no mode continues
/// with.
#[test]
fn lock_table_read_only_and_misspelt_modes_answer_as_pg() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    fresh_table(&addr);
    let mut s = connect(&addr);
    ok(&mut s, "BEGIN READ ONLY");
    ok(&mut s, "LOCK TABLE t IN ACCESS EXCLUSIVE MODE");
    ok(&mut s, "ROLLBACK");
    ok(&mut s, "BEGIN");
    assert_eq!(
        q(&mut s, "LOCK TABLE t IN SHARE ROW MODE").unwrap_err(),
        "42601 syntax error at or near \"MODE\""
    );
    ok(&mut s, "ROLLBACK");
}

/// 9.2.0 — a READ COMMITTED statement that waited for a row re-checks the
/// rows its own snapshot matched, at their newest version, and does not
/// take up a row the snapshot never saw. PostgreSQL 18, measured with A
/// inserting row 1 and moving row 0 to 5 in an open transaction that then
/// commits: every answer below is PostgreSQL's. SPG used to run the
/// statement again under a new snapshot, and changed, deleted or locked
/// row 1 as well.
#[test]
fn a_statement_that_waited_rechecks_only_the_rows_its_snapshot_matched() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let a_writes = [
        "INSERT INTO t VALUES (1, 1)",
        "UPDATE t SET v = 5 WHERE id = 0",
    ];
    for (other, answer, after) in [
        ("UPDATE t SET v = v + 100", vec![], vec!["0|105", "1|1"]),
        (
            "UPDATE t SET v = v + 1000 WHERE v < 3",
            vec![],
            vec!["0|5", "1|1"],
        ),
        ("DELETE FROM t", vec![], vec!["1|1"]),
        ("DELETE FROM t WHERE v < 3", vec![], vec!["0|5", "1|1"]),
        (
            "SELECT id FROM t ORDER BY id FOR UPDATE",
            vec!["0"],
            vec!["0|5", "1|1"],
        ),
    ] {
        fresh_table(&addr);
        let (r, waited) = beside(&addr, &a_writes, other, "COMMIT", HOLD);
        assert!(waited, "{other}: waited for the writer");
        assert_eq!(r.expect(other), answer, "{other}");
        let mut s = connect(&addr);
        assert_eq!(
            ok(&mut s, "SELECT id, v FROM t ORDER BY id"),
            after,
            "{other}"
        );
    }
}

/// Session A runs `hold` in a transaction; session B then runs `other`
/// and waits for A. Once B is seen waiting, a third session runs each of
/// `looks` (`{a}` and `{b}` stand for the two sessions' pids). A then
/// commits, B finishes, and `after` is run. Returns the answers to
/// `looks`, then to `after`.
fn watch_a_wait(
    addr: &str,
    hold: &[&str],
    other: &str,
    looks: &[&str],
    after: &[&str],
) -> (
    Vec<Result<Vec<String>, String>>,
    Vec<Result<Vec<String>, String>>,
) {
    let mut a = connect(addr);
    let a_pid = ok(&mut a, "SELECT pg_backend_pid()").remove(0);
    ok(&mut a, "BEGIN");
    for sql in hold {
        ok(&mut a, sql);
    }
    let mut b = connect(addr);
    let b_pid = ok(&mut b, "SELECT pg_backend_pid()").remove(0);
    let other = other.to_string();
    let waiter = std::thread::spawn(move || q(&mut b, &other));
    let mut c = connect(addr);
    let is_waiting = format!("SELECT wait_event_type FROM pg_stat_activity WHERE pid = {b_pid}");
    assert!(
        common::wait_until(Duration::from_secs(10), || {
            q(&mut c, &is_waiting).is_ok_and(|r| r == ["Lock"])
        }),
        "B never waited: {:?}",
        q(&mut c, &is_waiting)
    );
    let fill = |sql: &str| sql.replace("{a}", &a_pid).replace("{b}", &b_pid);
    let seen = looks.iter().map(|sql| q(&mut c, &fill(sql))).collect();
    ok(&mut a, "COMMIT");
    waiter.join().unwrap().expect("B ran once A committed");
    let later = after.iter().map(|sql| q(&mut c, &fill(sql))).collect();
    (seen, later)
}

/// A statement waiting for a row is visible to a monitor, in the shape
/// PostgreSQL 18 gives it. SPG listed nothing that was not granted,
/// `pg_blocking_pids` answered NULL whoever waited, and `pg_locks` could
/// not be joined to anything (`relation "pg_locks" does not exist`).
#[test]
fn a_statement_waiting_for_a_row_is_seen_as_pg_shows_it() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    fresh_table(&addr);
    let (seen, later) = watch_a_wait(
        &addr,
        &["UPDATE t SET v = 1 WHERE id = 0"],
        "UPDATE t SET v = 2 WHERE id = 0",
        &[
            "SELECT locktype, mode, granted, waitstart IS NOT NULL FROM pg_locks \
             WHERE pid = {b} ORDER BY 1, 2",
            "SELECT relation = 't'::regclass, page, tuple FROM pg_locks \
             WHERE pid = {b} AND locktype = 'tuple'",
            "SELECT pg_blocking_pids({b}) = ARRAY[{a}], pg_blocking_pids({a})",
            "SELECT wait_event_type, wait_event FROM pg_stat_activity WHERE pid = {b}",
            "SELECT l.locktype, l.mode FROM pg_locks l JOIN pg_class c ON c.oid = l.relation \
             WHERE c.relname = 't' AND l.pid = {a}",
            "SELECT count(*) FROM pg_locks h JOIN pg_locks w ON h.transactionid = w.transactionid \
             WHERE h.granted AND NOT w.granted AND h.pid = {a} AND w.pid = {b}",
            "SELECT count(*) FROM pg_stat_activity blocked JOIN pg_stat_activity blocking \
             ON blocking.pid = ANY(pg_blocking_pids(blocked.pid)) \
             WHERE blocked.pid = {b} AND blocking.pid = {a}",
        ],
        &[
            "SELECT count(*) FROM pg_locks WHERE pid IN ({a}, {b})",
            "SELECT pg_blocking_pids({b})",
        ],
    );
    let expect: [&[&str]; 7] = [
        &[
            "relation|RowExclusiveLock|t|f",
            "transactionid|ExclusiveLock|t|f",
            "transactionid|ShareLock|f|t",
            "tuple|ExclusiveLock|t|f",
        ],
        &["t|0|1"],
        &["t|{}"],
        &["Lock|transactionid"],
        &["relation|RowExclusiveLock"],
        &["1"],
        &["1"],
    ];
    for (got, want) in seen.iter().zip(expect) {
        assert_eq!(
            got,
            &Ok(want.iter().map(|w| w.to_string()).collect::<Vec<_>>())
        );
    }
    assert_eq!(
        later,
        [Ok(vec!["0".to_string()]), Ok(vec!["{}".to_string()])]
    );
}

/// The waiter's `tuple` lock carries the strength it asked for, under
/// PostgreSQL's mode names (measured on 18.6).
#[test]
fn a_waiter_holds_its_row_in_the_mode_pg_names() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    for (hold, other, mode) in [
        (
            "DELETE FROM t WHERE id = 0",
            "SELECT id FROM t WHERE id = 0 FOR KEY SHARE",
            "AccessShareLock",
        ),
        (
            "UPDATE t SET v = 1 WHERE id = 0",
            "SELECT id FROM t WHERE id = 0 FOR SHARE",
            "RowShareLock",
        ),
        (
            "UPDATE t SET v = 1 WHERE id = 0",
            "SELECT id FROM t WHERE id = 0 FOR NO KEY UPDATE",
            "ExclusiveLock",
        ),
        (
            "UPDATE t SET v = 1 WHERE id = 0",
            "SELECT id FROM t WHERE id = 0 FOR UPDATE",
            "AccessExclusiveLock",
        ),
        (
            "UPDATE t SET v = 1 WHERE id = 0",
            "DELETE FROM t WHERE id = 0",
            "AccessExclusiveLock",
        ),
    ] {
        fresh_table(&addr);
        let (seen, _) = watch_a_wait(
            &addr,
            &[hold],
            other,
            &["SELECT mode FROM pg_locks WHERE pid = {b} AND locktype = 'tuple'"],
            &[],
        );
        assert_eq!(seen, [Ok(vec![mode.to_string()])], "{other}");
    }
}

/// A statement waiting for a table is seen waiting for it.
#[test]
fn a_statement_waiting_for_a_table_is_seen_as_pg_shows_it() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    fresh_table(&addr);
    let (seen, _) = watch_a_wait(
        &addr,
        &["LOCK TABLE t IN ACCESS EXCLUSIVE MODE"],
        "SELECT count(*) FROM t",
        &[
            "SELECT locktype, relation = 't'::regclass, mode, granted, waitstart IS NOT NULL \
             FROM pg_locks WHERE pid = {b}",
            "SELECT pg_blocking_pids({b}) = ARRAY[{a}]",
            "SELECT wait_event_type, wait_event FROM pg_stat_activity WHERE pid = {b}",
        ],
        &[],
    );
    let expect: [&[&str]; 3] = [
        &["relation|t|AccessShareLock|f|t"],
        &["t"],
        &["Lock|relation"],
    ];
    for (got, want) in seen.iter().zip(expect) {
        assert_eq!(
            got,
            &Ok(want.iter().map(|w| w.to_string()).collect::<Vec<_>>())
        );
    }
}

/// `pg_locks` has PostgreSQL 18's sixteen columns, with its types.
#[test]
fn pg_locks_has_pg_columns() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addr);
    assert_eq!(
        ok(
            &mut s,
            "SELECT string_agg(attname || ':' || atttypid::regtype::text, ' ' ORDER BY attnum) \
             FROM pg_attribute WHERE attrelid = 'pg_locks'::regclass AND attnum > 0"
        ),
        [
            "locktype:text database:oid relation:oid page:integer tuple:smallint \
          virtualxid:text transactionid:xid classid:oid objid:oid objsubid:smallint \
          virtualtransaction:text pid:integer mode:text granted:boolean fastpath:boolean \
          waitstart:timestamp with time zone"
        ]
    );
}

/// Runs `sql` on a new session in the background once it has been seen
/// waiting for a lock; returns its pid and its answer to come.
fn start_waiting(
    addr: &str,
    sql: &str,
) -> (String, std::thread::JoinHandle<Result<Vec<String>, String>>) {
    let mut s = connect(addr);
    let pid = ok(&mut s, "SELECT pg_backend_pid()").remove(0);
    let sql = sql.to_string();
    let run = std::thread::spawn(move || q(&mut s, &sql));
    let mut c = connect(addr);
    let asks = format!("SELECT wait_event_type FROM pg_stat_activity WHERE pid = {pid}");
    assert!(
        common::wait_until(Duration::from_secs(10), || {
            q(&mut c, &asks).is_ok_and(|r| r == ["Lock"])
        }),
        "never seen waiting: {:?}",
        q(&mut c, &asks)
    );
    (pid, run)
}

/// A DDL that comes while a statement waits for a row runs after it, as
/// in PostgreSQL 18. The statement kept no table lock between its tries,
/// so the DDL went first and the statement then failed with `column "v"
/// does not exist`.
#[test]
fn a_ddl_waits_behind_a_statement_that_waits() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    for (waiter, answer) in [
        ("UPDATE t SET v = 2 WHERE id = 0", vec![]),
        (
            "SELECT v FROM t WHERE id = 0 FOR UPDATE",
            vec!["1".to_string()],
        ),
    ] {
        fresh_table(&addr);
        let mut a = connect(&addr);
        ok(&mut a, "BEGIN");
        ok(&mut a, "UPDATE t SET v = 1 WHERE id = 0");
        let (_, b) = start_waiting(&addr, waiter);
        let (_, c) = start_waiting(&addr, "ALTER TABLE t DROP COLUMN v");
        ok(&mut a, "COMMIT");
        assert_eq!(b.join().unwrap(), Ok(answer), "{waiter}");
        assert_eq!(c.join().unwrap(), Ok(vec![]), "{waiter}");
        let mut s = connect(&addr);
        assert_eq!(ok(&mut s, "SELECT * FROM t"), ["0"], "{waiter}");
    }
}

/// A transaction that alters the table a statement is waiting in closes a
/// cycle: the statement gives way with a deadlock, as in PostgreSQL 18.
/// Holding its table lock across tries without an identity the deadlock
/// check knows would leave both waiting for ever.
#[test]
fn a_transaction_altering_the_table_a_statement_waits_in_is_a_deadlock() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    for waiter in [
        "UPDATE t SET v = 2 WHERE id = 0",
        "SELECT v FROM t WHERE id = 0 FOR UPDATE",
    ] {
        fresh_table(&addr);
        let mut a = connect(&addr);
        ok(&mut a, "BEGIN");
        ok(&mut a, "UPDATE t SET v = 1 WHERE id = 0");
        let (_, b) = start_waiting(&addr, waiter);
        ok(&mut a, "ALTER TABLE t ADD COLUMN w int");
        assert_eq!(
            b.join().unwrap(),
            Err("40P01 deadlock detected".to_string()),
            "{waiter}"
        );
        ok(&mut a, "COMMIT");
        let mut s = connect(&addr);
        assert_eq!(ok(&mut s, "SELECT * FROM t"), ["0|1|NULL"], "{waiter}");
    }
}

/// `pg_stat_activity` says what each session waits for in PostgreSQL 18's
/// names. Every statement read `Lock` / `write_lock` for as long as it
/// ran, so a monitor saw lock contention wherever a query was running.
#[test]
fn wait_events_name_what_a_session_waits_for() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut idle = connect(&addr);
    let idle_pid = ok(&mut idle, "SELECT pg_backend_pid()").remove(0);
    ok(&mut idle, "BEGIN");
    ok(&mut idle, "SELECT 1");
    let mut sleeper = connect(&addr);
    let sleeper_pid = ok(&mut sleeper, "SELECT pg_backend_pid()").remove(0);
    let sleeping = std::thread::spawn(move || q(&mut sleeper, "SELECT pg_sleep(2)"));
    let mut c = connect(&addr);
    let asks = format!(
        "SELECT CASE pid WHEN {idle_pid} THEN 'idle' WHEN {sleeper_pid} THEN 'sleeping' \
         ELSE 'self' END, coalesce(wait_event_type, 'NULL'), coalesce(wait_event, 'NULL') \
         FROM pg_stat_activity WHERE pid IN ({idle_pid}, {sleeper_pid}, pg_backend_pid()) \
         ORDER BY 1"
    );
    let want = [
        "idle|Client|ClientRead",
        "self|NULL|NULL",
        "sleeping|Timeout|PgSleep",
    ];
    assert!(
        common::wait_until(Duration::from_secs(10), || {
            q(&mut c, &asks).is_ok_and(|r| r == want)
        }),
        "{:?}",
        q(&mut c, &asks)
    );
    sleeping.join().unwrap().expect("pg_sleep");
    ok(&mut idle, "COMMIT");
}

/// `pg_backend_pid()` answers the caller in every clause, as in
/// PostgreSQL 18. Evaluated in a WHERE, EXISTS or ORDER BY it answered 1,
/// so a monitor's `WHERE pid <> pg_backend_pid()` kept its own rows.
#[test]
fn pg_backend_pid_answers_the_caller_in_every_clause() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addr);
    ok(&mut s, "CREATE TABLE u (p int)");
    // The caller's pid from a source that does not ask pg_backend_pid().
    ok(&mut s, "SET application_name = 'pid_pin'");
    ok(
        &mut s,
        "INSERT INTO u SELECT pid FROM pg_stat_activity WHERE application_name = 'pid_pin'",
    );
    ok(&mut s, "INSERT INTO u VALUES (0)");
    for sql in [
        "SELECT count(*) = 1 FROM u WHERE p = pg_backend_pid()",
        "SELECT count(*) = 2 FROM u a JOIN u b ON true WHERE a.p = pg_backend_pid()",
        "SELECT count(*) = 1 FROM u a JOIN u b ON a.p = b.p AND a.p = pg_backend_pid()",
        "SELECT count(*) = 2 FROM u a WHERE EXISTS (SELECT 1 FROM u b WHERE b.p = pg_backend_pid())",
        "SELECT count(*) FILTER (WHERE p = pg_backend_pid()) = 1 FROM u",
        "SELECT count(*) = 1 FROM (WITH c AS (SELECT p FROM u) SELECT * FROM c \
         WHERE p = pg_backend_pid()) s",
        "SELECT count(*) = 1 FROM pg_stat_activity a JOIN pg_stat_activity b \
         ON a.pid = b.pid WHERE a.pid = pg_backend_pid()",
        "SELECT count(*) = 1 FROM (SELECT p FROM u GROUP BY p HAVING p = pg_backend_pid()) s",
        "SELECT (SELECT p FROM u ORDER BY p = pg_backend_pid() DESC LIMIT 1) = pg_backend_pid()",
    ] {
        assert_eq!(ok(&mut s, sql), ["t"], "{sql}");
    }
}

/// Adding a foreign key locks the table it references, as PostgreSQL 18
/// does (`ShareRowExclusive` on both). It locked only its own table, so
/// another session could delete the referenced row while the constraint
/// was being added, and once both committed the constraint stood over a
/// row that broke it.
#[test]
fn adding_a_foreign_key_holds_back_a_change_to_the_row_it_references() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    for change in [
        "DELETE FROM p WHERE id = 1",
        "UPDATE p SET id = 9 WHERE id = 1",
    ] {
        let mut s = connect(&addr);
        ok(&mut s, "DROP TABLE IF EXISTS c");
        ok(&mut s, "DROP TABLE IF EXISTS p");
        ok(&mut s, "CREATE TABLE p (id int PRIMARY KEY)");
        ok(&mut s, "CREATE TABLE c (id int, pid int)");
        ok(&mut s, "INSERT INTO p VALUES (1), (2)");
        ok(&mut s, "INSERT INTO c VALUES (1, 1)");
        let mut a = connect(&addr);
        ok(&mut a, "BEGIN");
        ok(
            &mut a,
            "ALTER TABLE c ADD CONSTRAINT fk FOREIGN KEY (pid) REFERENCES p (id)",
        );
        let (_, b) = start_waiting(&addr, change);
        ok(&mut a, "COMMIT");
        let answer = b.join().unwrap();
        assert!(
            answer.as_ref().is_err_and(|e| e.starts_with("23503")),
            "{change}: {answer:?}"
        );
        assert_eq!(
            ok(
                &mut s,
                "SELECT count(*) FROM c WHERE pid NOT IN (SELECT id FROM p)"
            ),
            ["0"],
            "{change}"
        );
    }
}

/// `VALIDATE CONSTRAINT` and `CLUSTER ON` take `ShareUpdateExclusive`, as
/// in PostgreSQL 18: reads and writes of the table go on beside them.
#[test]
fn validating_a_constraint_lets_reads_and_writes_go_on() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    for sub in ["VALIDATE CONSTRAINT ck", "CLUSTER ON ti"] {
        fresh_table(&addr);
        let mut s = connect(&addr);
        ok(
            &mut s,
            "ALTER TABLE t ADD CONSTRAINT ck CHECK (v >= 0) NOT VALID",
        );
        ok(&mut s, "CREATE INDEX ti ON t (v)");
        let mut a = connect(&addr);
        ok(&mut a, "BEGIN");
        ok(&mut a, &format!("ALTER TABLE t {sub}"));
        assert_eq!(
            ok(
                &mut s,
                "SELECT mode FROM pg_locks WHERE relation = 't'::regclass AND granted"
            ),
            ["ShareUpdateExclusiveLock"],
            "{sub}"
        );
        assert_eq!(ok(&mut s, "SELECT count(*) FROM t"), ["1"], "{sub}");
        ok(&mut s, "UPDATE t SET v = 3 WHERE id = 0");
        ok(&mut a, "COMMIT");
    }
}

const MERGE_DELETE: &str = "MERGE INTO md USING (SELECT id FROM md WHERE id <= 2) s \
     ON md.id = s.id WHEN MATCHED THEN DELETE";

fn fresh_md(addr: &str) -> TcpStream {
    let mut s = connect(addr);
    ok(&mut s, "DROP TABLE IF EXISTS md");
    ok(&mut s, "CREATE TABLE md (id int PRIMARY KEY, v int)");
    ok(
        &mut s,
        "INSERT INTO md SELECT g, g FROM generate_series(1, 5) g",
    );
    s
}

/// A MERGE's deletes leave a REPEATABLE READ reader's snapshot alone, as
/// a DELETE's do. They removed the rows outright, from under every reader
/// of the committed tables: the reader counted 5, then 3.
#[test]
fn a_merge_delete_keeps_out_of_a_repeatable_read_snapshot() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = fresh_md(&addr);
    let mut reader = connect(&addr);
    ok(&mut reader, "BEGIN ISOLATION LEVEL REPEATABLE READ");
    assert_eq!(ok(&mut reader, "SELECT count(*) FROM md"), ["5"]);
    ok(&mut s, MERGE_DELETE);
    assert_eq!(ok(&mut reader, "SELECT count(*) FROM md"), ["5"]);
    ok(&mut reader, "COMMIT");
    assert_eq!(ok(&mut reader, "SELECT count(*) FROM md"), ["3"]);
}

/// A MERGE inside a transaction keeps its savepoints, and takes
/// `RowExclusive` on its target, as a DELETE does. It moved the transaction
/// off its in-place writes, and `ROLLBACK TO` then said the savepoint did
/// not exist.
#[test]
fn a_merge_in_a_transaction_keeps_its_savepoints_and_locks_its_target() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = fresh_md(&addr);
    ok(&mut s, "BEGIN");
    ok(&mut s, "SAVEPOINT sp");
    ok(&mut s, MERGE_DELETE);
    assert_eq!(
        ok(
            &mut s,
            "SELECT mode FROM pg_locks WHERE relation = 'md'::regclass AND pid = pg_backend_pid() \
             ORDER BY mode"
        ),
        ["AccessShareLock", "RowExclusiveLock"]
    );
    ok(&mut s, "ROLLBACK TO sp");
    ok(&mut s, "COMMIT");
    assert_eq!(ok(&mut s, "SELECT count(*) FROM md"), ["5"]);
}

/// Two SERIALIZABLE transactions that each read the table and MERGE a
/// different row cannot both commit — the same write skew two UPDATEs
/// are refused for. A MERGE's write was never recorded against the
/// table, so both committed.
#[test]
fn merge_write_skew_is_refused_under_serializable() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addr);
    ok(&mut s, "CREATE TABLE sk (id int PRIMARY KEY, v int)");
    ok(&mut s, "INSERT INTO sk VALUES (1, 1), (2, 1)");
    let merge = |id: u8| {
        format!(
            "MERGE INTO sk USING (SELECT {id} AS id) s ON sk.id = s.id \
             WHEN MATCHED THEN UPDATE SET v = 0"
        )
    };
    let mut a = connect(&addr);
    let mut b = connect(&addr);
    for c in [&mut a, &mut b] {
        ok(c, "BEGIN ISOLATION LEVEL SERIALIZABLE");
        assert_eq!(ok(c, "SELECT sum(v) FROM sk"), ["2"]);
    }
    ok(&mut b, &merge(2));
    ok(&mut b, "COMMIT");
    let refused = q(&mut a, &merge(1)).and_then(|_| q(&mut a, "COMMIT"));
    assert!(
        refused.as_ref().is_err_and(|e| e.starts_with("40001")),
        "{refused:?}"
    );
    assert_eq!(ok(&mut s, "SELECT sum(v) FROM sk"), ["1"]);
}
