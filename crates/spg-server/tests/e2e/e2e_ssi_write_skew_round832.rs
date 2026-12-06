//! r832 — SERIALIZABLE detects the conflict snapshot isolation cannot see.
//!
//! `SET TRANSACTION ISOLATION LEVEL SERIALIZABLE` was accepted and `SHOW`
//! answered `serializable`, but nothing proved a conflict was ever
//! detected — an isolation level that only reports itself is worse than
//! not offering one, because an application trusts it and stops taking
//! its own locks.
//!
//! Write skew is the shape that separates the two. Each transaction
//! reads what the other is about to write, so neither sees a conflicting
//! ROW; the anomaly is in the read/write dependency between them, which
//! is exactly what snapshot isolation misses and SSI is for.
//!
//! Measured against PG18 over the same interleaving, driven through two
//! psql sessions: T1 commits, T2 aborts with `could not serialize access
//! due to read/write dependencies among transactions`, and the table ends
//! four rows black. SPG answers the same, with 40001 and PG's sentence.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(30);

struct PgMessage {
    ty: u8,
    body: Vec<u8>,
}

fn read_message(s: &mut TcpStream) -> PgMessage {
    let mut header = [0u8; 5];
    s.read_exact(&mut header).expect("header");
    let ty = header[0];
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let mut body = vec![0u8; len.saturating_sub(4)];
    if !body.is_empty() {
        s.read_exact(&mut body).expect("body");
    }
    PgMessage { ty, body }
}

fn send_startup(s: &mut TcpStream) {
    let mut body = Vec::new();
    body.extend_from_slice(&196_608_u32.to_be_bytes());
    body.extend_from_slice(b"user\0anyone\0\0");
    let total = u32::try_from(body.len() + 4).unwrap();
    let mut out = Vec::new();
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
}

fn send_query(s: &mut TcpStream, sql: &str) {
    let mut body = Vec::with_capacity(sql.len() + 1);
    body.extend_from_slice(sql.as_bytes());
    body.push(0);
    let total = u32::try_from(body.len() + 4).unwrap();
    let mut out = Vec::new();
    out.push(b'Q');
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
}

fn read_until_ready(s: &mut TcpStream) -> Vec<PgMessage> {
    let mut out = Vec::new();
    loop {
        let m = read_message(s);
        let z = m.ty == b'Z';
        out.push(m);
        if z {
            return out;
        }
    }
}

fn q(s: &mut TcpStream, sql: &str) -> Vec<PgMessage> {
    send_query(s, sql);
    read_until_ready(s)
}

fn open(addr: &str) -> TcpStream {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    send_startup(&mut s);
    let _ = read_until_ready(&mut s);
    s
}

fn error_field(msgs: &[PgMessage], want: u8) -> Option<String> {
    let m = msgs.iter().find(|m| m.ty == b'E')?;
    let mut i = 0;
    while i < m.body.len() && m.body[i] != 0 {
        let code = m.body[i];
        let start = i + 1;
        let end = start + m.body[start..].iter().position(|&b| b == 0)?;
        if code == want {
            return Some(String::from_utf8_lossy(&m.body[start..end]).into_owned());
        }
        i = end + 1;
    }
    None
}

fn col0(msgs: &[PgMessage]) -> Vec<String> {
    let mut out = Vec::new();
    for m in msgs.iter().filter(|m| m.ty == b'D') {
        let len = i32::from_be_bytes([m.body[2], m.body[3], m.body[4], m.body[5]]);
        if len < 0 {
            out.push(String::new());
            continue;
        }
        out.push(String::from_utf8_lossy(&m.body[6..6 + len as usize]).into_owned());
    }
    out
}

fn ok(s: &mut TcpStream, sql: &str) -> Vec<PgMessage> {
    let msgs = q(s, sql);
    assert_eq!(
        error_field(&msgs, b'C'),
        None,
        "statement failed: {sql} -> {}",
        error_field(&msgs, b'M').unwrap_or_default()
    );
    msgs
}

fn execute_prepared(s: &mut TcpStream, sql: &str, params: &[&str]) {
    use super::e2e_pg_extended::{send_bind_text, send_execute, send_parse, send_sync};

    send_parse(s, "", sql);
    send_bind_text(s, "", "", params);
    send_execute(s, "");
    send_sync(s);
    let result = read_until_ready(s);
    assert_eq!(error_field(&result, b'C'), None);
    assert!(result.iter().any(|message| message.ty == b'C'));
}

fn spawn(label: &str) -> (common::ChildGuard, common::ServerAddrs) {
    let nanos = crate::common::unique_nanos();
    let dir: PathBuf = crate::common::tmp_base().join(format!("spg-e2e-ssi-{label}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    (common::ChildGuard(raw), addrs)
}

#[test]
fn serializable_autocommit_participates_in_dependencies() {
    let (_child, addrs) = spawn("implicit");
    let addr = addrs.pgwire.as_ref().unwrap();
    let mut setup = open(addr);
    let mut explicit = open(addr);
    let mut implicit = open(addr);
    ok(&mut setup, "CREATE TABLE allocations (amount INT)");
    ok(&mut setup, "CREATE TABLE reservations (amount INT)");

    for (isolation, prepared, reads_reservations, conflict) in [
        ("serializable", false, true, true),
        ("serializable", true, true, true),
        ("serializable", false, false, false),
        ("read committed", false, true, false),
    ] {
        ok(&mut setup, "TRUNCATE allocations, reservations");
        ok(
            &mut implicit,
            &format!("SET default_transaction_isolation = '{isolation}'"),
        );
        ok(&mut explicit, "BEGIN ISOLATION LEVEL SERIALIZABLE");
        assert_eq!(
            col0(&ok(&mut explicit, "SELECT count(*) FROM allocations")),
            ["0"]
        );
        ok(&mut explicit, "INSERT INTO reservations VALUES (1)");
        if prepared {
            execute_prepared(
                &mut implicit,
                "INSERT INTO allocations SELECT count(*) + $1::integer FROM reservations",
                &["1"],
            );
        } else if reads_reservations {
            ok(
                &mut implicit,
                "INSERT INTO allocations SELECT count(*) + 1 FROM reservations",
            );
        } else {
            ok(&mut implicit, "INSERT INTO allocations VALUES (1)");
        }
        let result = q(&mut explicit, "COMMIT");
        assert_eq!(
            error_field(&result, b'C').as_deref(),
            conflict.then_some("40001"),
            "{isolation}, prepared={prepared}, reads_reservations={reads_reservations}"
        );
        assert_eq!(result.last().unwrap().body, b"I");
        assert_eq!(
            col0(&ok(&mut setup, "SELECT amount FROM allocations")),
            ["1"]
        );
        assert_eq!(
            col0(&ok(&mut setup, "SELECT count(*) FROM reservations")),
            [if conflict { "0" } else { "1" }]
        );
    }
}

#[test]
fn serializable_autocommit_and_conflicting_rollback_survive_wal_replay() {
    let dir = common::tmp_base().join(format!("spg-e2e-ssi-wal-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("spg.db");
    let spawn = || {
        common::ServerBuilder::new()
            .arg_path(&db)
            .with_pgwire()
            .spawn()
    };
    let (child, addrs) = spawn();
    let mut child = common::ChildGuard(child);
    let addr = addrs.pgwire.as_ref().unwrap();
    let mut setup = open(addr);
    let mut explicit = open(addr);
    let mut implicit = open(addr);
    ok(&mut setup, "CREATE TABLE allocations (amount INT)");
    ok(&mut setup, "CREATE TABLE reservations (amount INT)");
    ok(
        &mut implicit,
        "SET default_transaction_isolation = 'serializable'",
    );
    ok(&mut explicit, "BEGIN ISOLATION LEVEL SERIALIZABLE");
    assert_eq!(
        col0(&ok(&mut explicit, "SELECT count(*) FROM allocations")),
        ["0"]
    );
    execute_prepared(
        &mut implicit,
        "INSERT INTO allocations SELECT count(*) + $1::integer FROM reservations",
        &["3"],
    );
    ok(&mut explicit, "INSERT INTO reservations VALUES (1)");
    assert_eq!(
        error_field(&q(&mut explicit, "COMMIT"), b'C').as_deref(),
        Some("40001")
    );

    // Kill without a shutdown checkpoint, so the next server reads the WAL.
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let (restarted, addrs) = spawn();
    let _restarted = common::ChildGuard(restarted);
    let mut after = open(addrs.pgwire.as_ref().unwrap());
    assert_eq!(
        col0(&ok(&mut after, "SELECT amount FROM allocations")),
        ["3"]
    );
    assert_eq!(
        col0(&ok(&mut after, "SELECT count(*) FROM reservations")),
        ["0"]
    );
}

#[test]
fn failed_serializable_autocommit_does_not_leave_dependencies() {
    let dir = common::tmp_base().join(format!("spg-e2e-ssi-fsync-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .env("SPG_FAIL_FSYNC_AT", "5")
        .env("SPG_SYNCHRONOUS_COMMIT", "on")
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(child);
    let addr = addrs.pgwire.as_ref().unwrap();
    let mut setup = open(addr);
    let mut explicit = open(addr);
    let mut implicit = open(addr);
    ok(&mut setup, "CREATE TABLE allocations (amount INT)");
    ok(&mut setup, "CREATE TABLE reservations (amount INT)");
    ok(
        &mut implicit,
        "SET default_transaction_isolation = 'serializable'",
    );
    ok(&mut explicit, "BEGIN ISOLATION LEVEL SERIALIZABLE");
    assert_eq!(
        col0(&ok(&mut explicit, "SELECT count(*) FROM allocations")),
        ["0"]
    );
    ok(&mut explicit, "INSERT INTO reservations VALUES (1)");
    // Flush the explicit transaction's BEGIN before failing the implicit writer's flush.
    ok(&mut setup, "CREATE TABLE durability_marker (k INT)");
    let failed = q(
        &mut implicit,
        "INSERT INTO allocations SELECT count(*) + 1 FROM reservations",
    );
    assert!(error_field(&failed, b'M').is_some_and(|msg| msg.contains("injected fsync failure")));
    ok(&mut explicit, "COMMIT");
    assert_eq!(
        col0(&ok(&mut setup, "SELECT count(*) FROM allocations")),
        ["0"]
    );
    assert_eq!(
        col0(&ok(&mut setup, "SELECT amount FROM reservations")),
        ["1"]
    );
}

#[test]
fn write_skew_between_two_serializable_transactions_aborts_one() {
    let (_child, addrs) = spawn("skew");
    let addr = addrs.pgwire.as_ref().unwrap();
    let mut setup = open(addr);
    ok(&mut setup, "CREATE TABLE mm (id INT, color TEXT)");
    ok(
        &mut setup,
        "INSERT INTO mm VALUES (1,'black'),(2,'black'),(3,'white'),(4,'white')",
    );

    let mut t1 = open(addr);
    let mut t2 = open(addr);
    ok(&mut t1, "BEGIN ISOLATION LEVEL SERIALIZABLE");
    ok(&mut t2, "BEGIN ISOLATION LEVEL SERIALIZABLE");

    // Each reads what the other is about to write. Neither sees a
    // conflicting row, which is why snapshot isolation lets this through.
    assert_eq!(
        col0(&ok(&mut t1, "SELECT count(*) FROM mm WHERE color='black'")),
        vec!["2"]
    );
    assert_eq!(
        col0(&ok(&mut t2, "SELECT count(*) FROM mm WHERE color='white'")),
        vec!["2"]
    );

    ok(&mut t1, "UPDATE mm SET color='black' WHERE color='white'");
    ok(&mut t2, "UPDATE mm SET color='white' WHERE color='black'");

    // First committer wins, as in PG.
    ok(&mut t1, "COMMIT");
    let second = q(&mut t2, "COMMIT");
    assert_eq!(
        error_field(&second, b'C').as_deref(),
        Some("40001"),
        "the second commit closes the dependency cycle and must abort; got: {}",
        error_field(&second, b'M').unwrap_or_else(|| "no error at all".into())
    );
    // PG's own sentence, word for word, so a client matching on text sees
    // no difference; what SPG found goes in the DETAIL, and the HINT is
    // PG's. 9.2.0 — the sentence had SPG's finding appended to it, which
    // a `contains` check here could not see.
    assert_eq!(
        error_field(&second, b'M').as_deref(),
        Some("could not serialize access due to read/write dependencies among transactions")
    );
    assert!(
        error_field(&second, b'D').is_some_and(|d| d.starts_with("Reason code: ")),
        "{:?}",
        error_field(&second, b'D')
    );
    assert_eq!(
        error_field(&second, b'H').as_deref(),
        Some("The transaction might succeed if retried.")
    );

    // And the outcome is the serial one: T1 ran, T2 did not.
    assert_eq!(
        col0(&ok(
            &mut setup,
            "SELECT count(*) FROM mm WHERE color='black'"
        )),
        vec!["4"],
        "T1's write stands and T2's is gone — the same state PG18 ends in"
    );
}

#[test]
fn the_same_interleaving_is_allowed_under_read_committed() {
    // The point of the pin above is that SERIALIZABLE detects something,
    // not that concurrent updates are refused in general. Under the
    // default level the identical interleaving commits both sides — PG
    // does too, which is exactly why the anomaly needs SSI to catch.
    let (_child, addrs) = spawn("rc");
    let addr = addrs.pgwire.as_ref().unwrap();
    let mut setup = open(addr);
    ok(&mut setup, "CREATE TABLE mm (id INT, color TEXT)");
    ok(
        &mut setup,
        "INSERT INTO mm VALUES (1,'black'),(2,'black'),(3,'white'),(4,'white')",
    );

    let mut t1 = open(addr);
    let mut t2 = open(addr);
    ok(&mut t1, "BEGIN");
    ok(&mut t2, "BEGIN");
    ok(&mut t1, "SELECT count(*) FROM mm WHERE color='black'");
    ok(&mut t2, "SELECT count(*) FROM mm WHERE color='white'");
    ok(&mut t1, "UPDATE mm SET color='black' WHERE color='white'");
    ok(&mut t1, "COMMIT");
    let second = q(&mut t2, "COMMIT");
    assert_eq!(
        error_field(&second, b'C'),
        None,
        "read committed does not police read/write dependencies: {}",
        error_field(&second, b'M').unwrap_or_default()
    );
}

/// 9.2.0 — the two COMMITs at once, from two connections. A COMMIT is
/// checked, then logged, and only then counted as written; two logged
/// together each passed the check against the other, so both committed
/// (2026-11-27: two runs in three, and 9.1.0 the same). Each round must
/// end with exactly one of them refused.
#[test]
fn write_skew_committed_at_the_same_moment_aborts_one() {
    let (_child, addrs) = spawn("skewnow");
    let addr = addrs.pgwire.as_ref().unwrap();
    let mut setup = open(addr);
    ok(
        &mut setup,
        "CREATE TABLE oc (id INT PRIMARY KEY, on_call BOOL)",
    );
    for round in 0..20 {
        ok(&mut setup, "DELETE FROM oc");
        ok(&mut setup, "INSERT INTO oc VALUES (1, true), (2, true)");
        let mut sessions: Vec<TcpStream> = (0..2).map(|_| open(addr)).collect();
        for (me, s) in sessions.iter_mut().enumerate() {
            ok(s, "BEGIN ISOLATION LEVEL SERIALIZABLE");
            assert_eq!(
                col0(&ok(s, "SELECT count(*) FROM oc WHERE on_call")),
                vec!["2"]
            );
            ok(
                s,
                &format!("UPDATE oc SET on_call = false WHERE id = {}", me + 1),
            );
        }
        let start = std::sync::Arc::new(std::sync::Barrier::new(2));
        let commits: Vec<_> = sessions
            .into_iter()
            .map(|mut s| {
                let start = std::sync::Arc::clone(&start);
                std::thread::spawn(move || {
                    start.wait();
                    error_field(&q(&mut s, "COMMIT"), b'C')
                })
            })
            .collect();
        let codes: Vec<Option<String>> = commits.into_iter().map(|t| t.join().unwrap()).collect();
        let refused = codes
            .iter()
            .filter(|c| c.as_deref() == Some("40001"))
            .count();
        assert_eq!(refused, 1, "round {round}: {codes:?}");
        assert_eq!(
            col0(&ok(&mut setup, "SELECT count(*) FROM oc WHERE on_call")),
            vec!["1"],
            "round {round}"
        );
    }
}

#[test]
fn serializable_reads_inside_sql_functions() {
    routine_reads(
        "sql",
        "SELECT count(*) FROM allocations",
        "SELECT count(*) FROM reservations",
        ["SELECT allocation_count()", "SELECT reservation_count()"],
    );
}

#[test]
fn serializable_reads_inside_plpgsql_functions() {
    routine_reads(
        "plpgsql",
        "DECLARE n bigint; BEGIN SELECT count(*) INTO n FROM allocations; RETURN n; END",
        "DECLARE n bigint; BEGIN SELECT count(*) INTO n FROM reservations; RETURN n; END",
        ["SELECT allocation_count()", "SELECT reservation_count()"],
    );
}

#[test]
fn serializable_reads_inside_functions_use_the_cte_callers_transaction() {
    routine_reads(
        "sql",
        "SELECT count(*) FROM allocations",
        "SELECT count(*) FROM reservations",
        [
            "WITH seed AS (SELECT 1) SELECT allocation_count() FROM seed",
            "WITH seed AS (SELECT 1) SELECT reservation_count() FROM seed",
        ],
    );
}

fn routine_reads(language: &str, allocation_body: &str, reservation_body: &str, calls: [&str; 2]) {
    let (_child, addrs) = spawn(language);
    let addr = addrs.pgwire.as_ref().unwrap();
    let mut a = open(addr);
    let mut b = open(addr);
    ok(&mut a, "CREATE TABLE allocations (amount INT)");
    ok(&mut a, "CREATE TABLE reservations (amount INT)");
    for (name, body) in [
        ("allocation_count", allocation_body),
        ("reservation_count", reservation_body),
    ] {
        ok(
            &mut a,
            &format!(
                "CREATE FUNCTION {name}() RETURNS bigint LANGUAGE {language} AS $fn${body}$fn$"
            ),
        );
    }
    for (isolation, conflict) in [("SERIALIZABLE", true), ("REPEATABLE READ", false)] {
        ok(&mut a, "TRUNCATE allocations, reservations");
        for connection in [&mut a, &mut b] {
            ok(connection, &format!("BEGIN ISOLATION LEVEL {isolation}"));
        }
        assert_eq!(col0(&ok(&mut a, calls[0])), ["0"]);
        assert_eq!(col0(&ok(&mut b, calls[1])), ["0"]);
        ok(&mut a, "INSERT INTO reservations VALUES (1)");
        ok(&mut b, "INSERT INTO allocations VALUES (1)");
        ok(&mut a, "COMMIT");
        assert_eq!(
            error_field(&q(&mut b, "COMMIT"), b'C').as_deref(),
            conflict.then_some("40001"),
            "{language} at {isolation}"
        );
        assert_eq!(
            col0(&ok(&mut a, "SELECT count(*) FROM allocations")),
            [if conflict { "0" } else { "1" }]
        );
        assert_eq!(
            col0(&ok(&mut a, "SELECT count(*) FROM reservations")),
            ["1"]
        );
    }
}

#[test]
fn serializable_function_cte_does_not_read_its_namesake() {
    let (_child, addrs) = spawn("cte-namesake");
    let addr = addrs.pgwire.as_ref().unwrap();
    let mut a = open(addr);
    let mut b = open(addr);
    ok(&mut a, "CREATE TABLE reservations (amount INT)");
    ok(&mut a, "CREATE TABLE allocations (amount INT)");
    ok(
        &mut a,
        "CREATE FUNCTION chosen_count() RETURNS int LANGUAGE sql AS
         $fn$WITH reservations AS (SELECT 1 AS n) SELECT n FROM reservations$fn$",
    );
    ok(&mut a, "BEGIN ISOLATION LEVEL SERIALIZABLE");
    ok(&mut b, "BEGIN ISOLATION LEVEL SERIALIZABLE");
    assert_eq!(col0(&ok(&mut b, "SELECT chosen_count()")), ["1"]);
    ok(&mut a, "INSERT INTO reservations VALUES (2)");
    ok(&mut b, "INSERT INTO allocations VALUES (3)");
    ok(&mut a, "COMMIT");
    ok(&mut b, "COMMIT");
    assert_eq!(col0(&ok(&mut a, "SELECT amount FROM reservations")), ["2"]);
    assert_eq!(col0(&ok(&mut a, "SELECT amount FROM allocations")), ["3"]);
}
