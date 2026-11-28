//! 9.2.0 — COMMIT and ROLLBACK in a top-level DO block or CALL, as
//! PostgreSQL 18.6 runs them: a COMMIT keeps the work so far whatever
//! becomes of the rest, a ROLLBACK takes back the work since the last
//! one, and only a body outside every transaction block, function and
//! EXCEPTION clause may end its transaction. What a statement kept
//! survives the server being killed, with and without a checkpoint
//! first, on the PostgreSQL wire and the native one, including a
//! statement that failed after its COMMIT. The answers are PostgreSQL's.

use std::io::{Read, Write};
use std::time::Duration;

use crate::common;
use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const RUN: &[(&str, &str)] = &[
    ("CREATE TABLE t (a int)", ""),
    (
        "CREATE PROCEDURE pc() LANGUAGE plpgsql AS $$ BEGIN INSERT INTO t VALUES (9); COMMIT; \
         INSERT INTO t VALUES (10); ROLLBACK; END $$",
        "",
    ),
    ("CALL pc()", ""),
    ("SELECT string_agg(a::text, ',' ORDER BY a) FROM t", "9"),
    (
        "DO $$ BEGIN INSERT INTO t VALUES (11); COMMIT; INSERT INTO t VALUES (12); \
         RAISE EXCEPTION 'late'; END $$",
        "ERROR:  P0001: late",
    ),
    ("SELECT string_agg(a::text, ',' ORDER BY a) FROM t", "9,11"),
    (
        "DO $$ BEGIN FOR i IN 1..3 LOOP INSERT INTO t VALUES (100 + i); \
         IF i % 2 = 0 THEN COMMIT; ELSE ROLLBACK; END IF; END LOOP; END $$",
        "",
    ),
    (
        "SELECT string_agg(a::text, ',' ORDER BY a) FROM t",
        "9,11,102",
    ),
    ("BEGIN", ""),
    (
        "CALL pc()",
        "ERROR:  2D000: invalid transaction termination",
    ),
    ("ROLLBACK", ""),
    (
        "DO $$ BEGIN BEGIN INSERT INTO t VALUES (14); COMMIT; EXCEPTION WHEN others THEN \
         INSERT INTO t VALUES (15); RAISE NOTICE 'caught %', SQLERRM; END; END $$",
        "",
    ),
    (
        "SELECT string_agg(a::text, ',' ORDER BY a) FROM t WHERE a > 13 AND a < 16",
        "15",
    ),
    ("DELETE FROM t WHERE a = 15", ""),
    (
        "CREATE PROCEDURE outer_p() LANGUAGE plpgsql AS $$ BEGIN CALL pc(); END $$",
        "",
    ),
    ("CALL outer_p()", ""),
    ("SELECT count(*) FROM t", "4"),
    (
        "DO $$ BEGIN INSERT INTO t VALUES (20); COMMIT AND CHAIN; INSERT INTO t VALUES (21); \
         ROLLBACK AND CHAIN; INSERT INTO t VALUES (22); END $$",
        "",
    ),
    (
        "DO $$ BEGIN COMMIT; SET TRANSACTION ISOLATION LEVEL REPEATABLE READ; \
         INSERT INTO t VALUES (30); END $$",
        "",
    ),
    (
        "DO $$ BEGIN INSERT INTO t VALUES (31); \
         SET TRANSACTION ISOLATION LEVEL REPEATABLE READ; END $$",
        "ERROR:  25001: SET TRANSACTION ISOLATION LEVEL must be called before any query",
    ),
    (
        "CREATE FUNCTION fc() RETURNS int LANGUAGE plpgsql AS $$ BEGIN COMMIT; RETURN 1; END $$",
        "",
    ),
    (
        "SELECT fc()",
        "ERROR:  2D000: invalid transaction termination",
    ),
    // a function is atomic wherever it is called from
    (
        "CREATE FUNCTION fw() RETURNS int LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO t VALUES (70); COMMIT; RETURN 1; END $$",
        "",
    ),
    (
        "DO $$ BEGIN PERFORM fw(); END $$",
        "ERROR:  2D000: invalid transaction termination",
    ),
    (
        "DO $$ BEGIN CREATE TABLE t2 (b int); INSERT INTO t2 VALUES (1); COMMIT; \
         INSERT INTO t2 VALUES (2); ROLLBACK; END $$",
        "",
    ),
    ("CREATE SEQUENCE sq", ""),
    (
        "DO $$ BEGIN PERFORM nextval('sq'); ROLLBACK; PERFORM nextval('sq'); COMMIT; END $$",
        "",
    ),
    ("CREATE TABLE src (i int)", ""),
    ("INSERT INTO src SELECT generate_series(1, 4)", ""),
    (
        "DO $$ DECLARE r record; BEGIN FOR r IN SELECT i FROM src ORDER BY i LOOP \
         INSERT INTO t VALUES (200 + r.i); IF r.i % 2 = 0 THEN COMMIT; ELSE ROLLBACK; END IF; \
         END LOOP; END $$",
        "",
    ),
    (
        "DO $$ BEGIN INSERT INTO t VALUES (40); COMMIT; INSERT INTO t VALUES (41); END $$",
        "",
    ), // refused for want of a privilege the replay does not lack: the log
    // says how far it went, not only what it was
    ("CREATE TABLE locked (a int)", ""),
    ("CREATE ROLE rr", ""),
    ("GRANT INSERT ON t TO rr", ""),
    ("SET ROLE rr", ""),
    (
        "DO $$ BEGIN INSERT INTO t VALUES (50); COMMIT; INSERT INTO t VALUES (51); \
         INSERT INTO locked VALUES (1); END $$",
        "ERROR:  42501: permission denied for table locked",
    ),
    ("RESET ROLE", ""),
    // the rows before the COMMIT stay committed
    (
        "SELECT pg_xact_status(xmin::text::xid8) FROM t WHERE a = 50",
        "committed",
    ),
];

const KEPT: &[(&str, &str)] = &[
    (
        "SELECT string_agg(a::text, ',' ORDER BY a) FROM t",
        "9,9,11,20,22,30,40,41,50,102,202,204",
    ),
    ("SELECT string_agg(b::text, ',') FROM t2", "1"),
    ("SELECT last_value FROM sq", "2"),
];

/// A transaction command is the body's own statement: its CONTEXT names it
/// and quotes no SQL.
#[test]
fn a_refused_transaction_command_is_named_in_its_context() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (body, at) in [
        ("COMMIT", "COMMIT"),
        ("COMMIT AND CHAIN", "COMMIT"),
        ("ROLLBACK", "ROLLBACK"),
    ] {
        ok(&mut s, "BEGIN");
        let msgs =
            crate::e2e_error_position_900::query(&mut s, &format!("DO $$ BEGIN {body}; END $$"));
        let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
        let field = |c| crate::e2e_error_position_900::field(&e.body, c);
        assert_eq!(field(b'C').as_deref(), Some("2D000"), "{body}");
        assert_eq!(
            field(b'W').as_deref(),
            Some(format!("PL/pgSQL function inline_code_block line 1 at {at}").as_str()),
            "{body}"
        );
        ok(&mut s, "ROLLBACK");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_body_ends_its_transactions_and_what_it_kept_survives_a_crash() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    check(&mut s, RUN);
    let mut child = across_restarts(&dir, child, |s| check(s, KEPT));
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A native-protocol statement's outcome: `Ok` at CommandComplete, or its error text.
pub(crate) fn native(s: &mut std::net::TcpStream, sql: &str) -> Result<(), String> {
    let mut out = Vec::new();
    spg_wire::encode(&spg_wire::build_query(sql), &mut out).unwrap();
    s.write_all(&out).unwrap();
    loop {
        let mut header = [0u8; spg_wire::FRAME_HEADER_LEN];
        s.read_exact(&mut header).unwrap();
        let len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let op = spg_wire::Op::from_byte(header[4]).unwrap();
        let mut payload = vec![0u8; len];
        s.read_exact(&mut payload).unwrap();
        match op {
            spg_wire::Op::CommandComplete => return Ok(()),
            spg_wire::Op::ErrorResponse | spg_wire::Op::Error => {
                let f = spg_wire::Frame { op, payload };
                return Err(spg_wire::parse_error_response(&f)
                    .unwrap_or("?")
                    .to_string());
            }
            _ => {}
        }
    }
}

#[test]
fn a_native_statement_that_failed_after_its_commit_keeps_it_across_a_crash() {
    let dir = unique_dir();
    let spawn = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("spg.db"))
            .arg("-")
            .arg_path(&dir.join("wal.log"))
            .with_pgwire()
            .spawn();
        (common::ChildGuard(raw), addrs)
    };
    let (mut guard, addrs) = spawn();
    let mut n = common::connect_to(&addrs.native);
    n.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    native(&mut n, "CREATE TABLE t (a int)").unwrap();
    native(&mut n, "CREATE SEQUENCE sq").unwrap();
    let late = native(
        &mut n,
        "DO $$ BEGIN INSERT INTO t VALUES (1); COMMIT; INSERT INTO t VALUES (2); \
         PERFORM nextval('sq'); PERFORM nextval('sq'); RAISE EXCEPTION 'late'; END $$",
    );
    assert!(late.is_err_and(|e| e.contains("late")));
    let _ = guard.0.kill();
    let _ = guard.0.wait();
    let (_guard, addrs) = spawn();
    let mut s = crate::e2e_table_locks_920::connect(&addrs.pgwire.expect("pgwire"));
    assert_eq!(
        ok(&mut s, "SELECT string_agg(a::text, ',' ORDER BY a) FROM t").join("\n"),
        "1"
    );
    let drawn: i64 = ok(&mut s, "SELECT last_value FROM sq")
        .join("")
        .parse()
        .unwrap();
    assert!(drawn >= 2, "the sequence went back to {drawn}");
}

/// A body that has committed and then waits for a row lock is run again
/// from its start once the lock is free, and the work before its COMMIT
/// is not done twice.
#[test]
fn a_body_that_waits_after_its_commit_does_its_work_once() {
    let dir = unique_dir();
    let (mut child, mut a) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE TABLE lk (id int PRIMARY KEY)",
        "INSERT INTO lk VALUES (1)",
        "BEGIN",
        "SELECT * FROM lk WHERE id = 1 FOR UPDATE",
    ] {
        ok(&mut a, sql);
    }
    let mut b = crate::e2e_drop_column_920::reconnect(&dir);
    let waiter = std::thread::spawn(move || {
        ok(
            &mut b,
            "DO $$ BEGIN INSERT INTO t VALUES (1); COMMIT; \
             PERFORM * FROM lk WHERE id = 1 FOR UPDATE; INSERT INTO t VALUES (2); END $$",
        );
        b
    });
    std::thread::sleep(Duration::from_millis(500));
    ok(&mut a, "COMMIT");
    let mut b = waiter.join().unwrap();
    check(
        &mut b,
        &[("SELECT string_agg(a::text, ',' ORDER BY a) FROM t", "1,2")],
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A follower applies a statement that failed after its COMMIT as far as
/// the primary kept it, and goes on to what follows; refusing it would
/// have stopped the stream there.
#[test]
fn a_follower_keeps_what_a_failed_body_committed() {
    let dir = unique_dir();
    let (p_raw, p_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .with_repl()
        .with_pgwire()
        .spawn();
    let _p = common::ChildGuard(p_raw);
    let (f_raw, f_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("f.db"))
        .arg("-")
        .arg_path(&dir.join("f.wal"))
        .env(
            "SPG_FOLLOW_OF",
            p_addrs.repl.as_ref().expect("repl").as_str(),
        )
        .with_pgwire()
        .spawn();
    let _f = common::ChildGuard(f_raw);
    let mut p = crate::e2e_table_locks_920::connect(&p_addrs.pgwire.expect("primary"));
    ok(&mut p, "CREATE TABLE t (a int)");
    check(
        &mut p,
        &[(
            "DO $$ BEGIN INSERT INTO t VALUES (1); COMMIT; INSERT INTO t VALUES (2); \
             RAISE EXCEPTION 'late'; END $$",
            "ERROR:  P0001: late",
        )],
    );
    ok(&mut p, "INSERT INTO t VALUES (99)");
    let mut f = crate::e2e_table_locks_920::connect(&f_addrs.pgwire.expect("follower"));
    let listing = "SELECT string_agg(a::text, ',' ORDER BY a) FROM t";
    let reached = common::wait_until(Duration::from_secs(10), || {
        crate::e2e_table_locks_920::q(&mut f, listing).is_ok_and(|r| r.join("") == "1,99")
    });
    assert!(reached, "the follower holds {:?}", ok(&mut f, listing));
}

/// The other transaction commands a body may not run, refused with
/// PostgreSQL's fields: `ROLLBACK TO SAVEPOINT` is no PL/pgSQL statement
/// at all, SAVEPOINT is refused as the body's own statement, a CALL of no
/// procedure points into the CALL, and a SQL procedure that cannot fill
/// its OUT parameter names itself.
#[test]
fn a_bodys_other_transaction_commands_are_refused_as_postgresql_refuses_them() {
    use crate::e2e_error_position_900::{at, field, query};
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t (a int)");
    let fields = |s: &mut std::net::TcpStream, sql: &str| {
        let msgs = query(s, sql);
        let e = msgs
            .iter()
            .find(|m| m.ty == b'E')
            .expect("refused")
            .body
            .clone();
        move |c| field(&e, c)
    };
    let to = "DO $$ BEGIN ROLLBACK TO SAVEPOINT s; END $$";
    let f = fields(&mut s, to);
    assert_eq!(f(b'C').as_deref(), Some("42601"));
    assert_eq!(f(b'M').as_deref(), Some("syntax error at or near \"TO\""));
    assert_eq!(f(b'P'), Some(at(to, "TO")));
    let f = fields(&mut s, "DO $$ BEGIN SAVEPOINT s; END $$");
    assert_eq!(f(b'C').as_deref(), Some("0A000"));
    assert_eq!(
        f(b'W').as_deref(),
        Some("PL/pgSQL function inline_code_block line 1 at SQL statement")
    );
    let f = fields(&mut s, "DO $$ BEGIN CALL nosuch(1); END $$");
    assert_eq!(
        f(b'M').as_deref(),
        Some("procedure nosuch(integer) does not exist")
    );
    assert_eq!(f(b'q').as_deref(), Some("CALL nosuch(1)"));
    assert_eq!(f(b'p').as_deref(), Some("6"));
    assert_eq!(
        f(b'W').as_deref(),
        Some("PL/pgSQL function inline_code_block line 1 at CALL")
    );
    let f = fields(
        &mut s,
        "CREATE PROCEDURE pw(a int, OUT b int) LANGUAGE sql AS $$ INSERT INTO t VALUES (a) $$",
    );
    assert_eq!(f(b'C').as_deref(), Some("42P13"));
    assert_eq!(f(b'W').as_deref(), Some("SQL function \"pw\""));
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A body that drew sequence values after its last COMMIT and then failed
/// is recovered to that COMMIT, and the sequence is not: no value it handed
/// out is handed out again.
#[test]
fn a_failed_bodys_sequence_values_are_not_handed_out_again_after_a_crash() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in ["CREATE TABLE t (a int)", "CREATE SEQUENCE sq"] {
        ok(&mut s, sql);
    }
    check(
        &mut s,
        &[(
            "DO $$ BEGIN INSERT INTO t VALUES (1); COMMIT; PERFORM nextval('sq'); \
             PERFORM nextval('sq'); PERFORM nextval('sq'); RAISE EXCEPTION 'late'; END $$",
            "ERROR:  P0001: late",
        )],
    );
    let mut child = across_restarts(&dir, child, |s| {
        let drawn: i64 = ok(s, "SELECT last_value FROM sq").join("").parse().unwrap();
        assert!(drawn >= 3, "the sequence went back to {drawn}");
        check(s, &[("SELECT string_agg(a::text, ',') FROM t", "1")]);
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
