//! 9.2.0 — transaction control by any spelling: after a comment (ORMs that
//! tag statements send `/* … */ COMMIT`), `ABORT`, `ROLLBACK WORK TO`, `AND
//! CHAIN`. The server read the first word of the text: a COMMIT after a
//! comment was acknowledged and gone after a crash, a ROLLBACK after one
//! was refused in a failed block. A statement that did not parse left the
//! block to be committed. Expected values are PostgreSQL 18.6's.

use crate::e2e_canned_audit_round320::tag;
use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_scalar, spawn};
use crate::e2e_table_locks_920::{ok, unique_dir};
use crate::e2e_utility_wire_shape_v7411::parse_describe_execute;

const ROWS: &str = "SELECT string_agg(a::text, ',' ORDER BY a) FROM tt";

#[test]
fn a_comment_before_transaction_control_changes_nothing() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE tt (a int)");
    for (a, begin, end) in [
        (1, "BEGIN", "/* c */ COMMIT"),
        (2, "-- c\nBEGIN", "commit/* c */"),
        (3, "BEGIN", "/* c */ ROLLBACK"),
        (4, "/* c */ START TRANSACTION", "COMMIT"),
    ] {
        ok(&mut s, begin);
        ok(&mut s, &format!("INSERT INTO tt VALUES ({a})"));
        ok(&mut s, end);
    }
    for sql in ["/* c */ BEGIN", "INSERT INTO tt VALUES (5)", "-- c\nCOMMIT"] {
        assert_eq!(parse_describe_execute(&mut s, sql).error, None, "{sql}");
    }
    ok(&mut s, "BEGIN");
    ok(&mut s, "CREATE TABLE made (a int)");
    ok(&mut s, "/* c */ COMMIT");
    ok(&mut s, "BEGIN");
    ok(&mut s, "INSERT INTO tt VALUES (6)");
    err(&mut s, "SELECT nosuch()");
    ok(&mut s, "/* c */ ROLLBACK");
    ok(&mut s, "/* c */ INSERT INTO tt VALUES (7) RETURNING a");
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, ROWS), "1,2,4,5,7");
        assert_eq!(one(s, "SELECT count(*) FROM made"), "0");
    });
    let _guard = crate::common::ChildGuard(child);
}

#[test]
fn the_block_ends_by_every_spelling() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE tt (a int)");
    for end in [
        "ABORT",
        "ABORT WORK",
        "abort transaction and no chain",
        "ROLLBACK WORK",
    ] {
        ok(&mut s, "BEGIN");
        ok(&mut s, "INSERT INTO tt VALUES (1)");
        ok(&mut s, end);
        err(&mut s, "SAVEPOINT s");
    }
    for to in ["ROLLBACK WORK TO s", "ROLLBACK TRANSACTION TO SAVEPOINT s"] {
        ok(&mut s, "BEGIN");
        ok(&mut s, "SAVEPOINT s");
        ok(&mut s, "INSERT INTO tt VALUES (2)");
        ok(&mut s, to);
        ok(&mut s, "COMMIT");
    }
    // the next transaction takes over the characteristics
    ok(&mut s, "BEGIN ISOLATION LEVEL SERIALIZABLE");
    ok(&mut s, "INSERT INTO tt VALUES (3)");
    ok(&mut s, "COMMIT AND CHAIN");
    assert_eq!(one(&mut s, "SHOW transaction_isolation"), "serializable");
    ok(&mut s, "INSERT INTO tt VALUES (4)");
    assert_eq!(
        parse_describe_execute(&mut s, "/* c */ ROLLBACK AND CHAIN").error,
        None
    );
    ok(&mut s, "INSERT INTO tt VALUES (5)");
    let chained = parse_describe_execute(&mut s, "COMMIT AND CHAIN");
    assert_eq!((chained.tag.as_str(), chained.error), ("COMMIT", None));
    ok(&mut s, "INSERT INTO tt VALUES (8)");
    ok(&mut s, "ABORT AND CHAIN");
    ok(&mut s, "END AND NO CHAIN");
    assert_eq!(one(&mut s, "SHOW transaction_isolation"), "read committed");
    ok(&mut s, "BEGIN");
    ok(&mut s, "INSERT INTO tt VALUES (6)");
    err(&mut s, "SELECT nosuch()");
    ok(&mut s, "COMMIT AND CHAIN");
    ok(&mut s, "INSERT INTO tt VALUES (7)");
    ok(&mut s, "COMMIT");
    for (sql, what) in [
        ("COMMIT AND CHAIN", "COMMIT AND CHAIN can only"),
        ("ABORT AND CHAIN", "ROLLBACK AND CHAIN can only"),
        ("SAVEPOINT s", "SAVEPOINT can only"),
        ("RELEASE s", "RELEASE SAVEPOINT can only"),
        ("ROLLBACK TO s", "ROLLBACK TO SAVEPOINT can only"),
        ("SELECT 1; SAVEPOINT s", "SAVEPOINT can only"),
    ] {
        let e = err(&mut s, sql);
        assert!(e.contains(what), "{sql}: {e}");
    }
    let child = across_restarts(&dir, child, |s| assert_eq!(one(s, ROWS), "3,5,7"));
    let _guard = crate::common::ChildGuard(child);
}

#[test]
fn a_statement_that_does_not_parse_fails_the_block() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE tt (a int)");
    for sql in ["selct", "ABORT TO s", "COMMIT AND CHAIN nonsense"] {
        ok(&mut s, "BEGIN");
        ok(&mut s, "INSERT INTO tt VALUES (1)");
        err(&mut s, sql);
        ok(&mut s, "COMMIT");
        ok(&mut s, "BEGIN");
        ok(&mut s, "INSERT INTO tt VALUES (2)");
        assert!(parse_describe_execute(&mut s, sql).error.is_some());
        ok(&mut s, "COMMIT");
    }
    ok(&mut s, "BEGIN");
    ok(&mut s, "INSERT INTO tt VALUES (3)");
    ok(&mut s, "SAVEPOINT s");
    err(&mut s, "selct");
    ok(&mut s, "ROLLBACK TO s");
    ok(&mut s, "COMMIT");
    let child = across_restarts(&dir, child, |s| assert_eq!(one(s, ROWS), "3"));
    let _guard = crate::common::ChildGuard(child);
}

#[test]
fn mysql_chains_across_a_crash() {
    let dir = unique_dir();
    let start = || {
        let (child, addrs) = crate::common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .with_mysqlwire()
            .spawn();
        (child, auth_open_mode(&addrs.mysqlwire.unwrap()))
    };
    let (mut child, mut s) = start();
    for sql in [
        "CREATE TABLE tt (a int)",
        "BEGIN",
        "INSERT INTO tt VALUES (1)",
        "/* c */ COMMIT AND CHAIN",
        "INSERT INTO tt VALUES (2)",
        "ROLLBACK AND CHAIN",
        "INSERT INTO tt VALUES (3)",
        "COMMIT AND CHAIN",
        "INSERT INTO tt VALUES (4)",
    ] {
        exec_ok(&mut s, sql);
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let (child, mut s) = start();
    let _guard = crate::common::ChildGuard(child);
    let rows = "SELECT group_concat(a ORDER BY a) FROM tt";
    assert_eq!(query_scalar(&mut s, rows), "1,3");
}

#[test]
fn the_tag_says_what_ran() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (sql, want) in [
        ("/* c */ BEGIN", "BEGIN"),
        ("/* c */ END", "COMMIT"),
        ("START TRANSACTION", "START TRANSACTION"),
        ("COMMIT AND CHAIN", "COMMIT"),
        ("ABORT AND CHAIN", "ROLLBACK"),
        ("SAVEPOINT s", "SAVEPOINT"),
        ("ROLLBACK WORK TO s", "ROLLBACK"),
        ("-- c\nRELEASE s", "RELEASE"),
        ("ABORT", "ROLLBACK"),
        ("/* c */ SELECT 1", "SELECT 1"),
        ("/* c */ CREATE TABLE tt (a int)", "CREATE TABLE"),
        ("/* c */ INSERT INTO tt VALUES (1)", "INSERT 0 1"),
        (
            "/* c */ INSERT INTO tt VALUES (1) RETURNING a",
            "INSERT 0 1",
        ),
    ] {
        assert_eq!(tag(&mut s, sql), want, "{sql}");
    }
    for end in ["/* c */ COMMIT", "END", "COMMIT AND CHAIN"] {
        ok(&mut s, "BEGIN");
        err(&mut s, "selct");
        assert_eq!(tag(&mut s, end), "ROLLBACK", "{end}");
        ok(&mut s, "ROLLBACK");
        ok(&mut s, "BEGIN");
        err(&mut s, "selct");
        assert_eq!(parse_describe_execute(&mut s, end).tag, "ROLLBACK", "{end}");
        ok(&mut s, "ROLLBACK");
    }
}

/// However the statement is run: a COPY, a script. An error of the
/// extended protocol is none of the next simple query's.
#[test]
fn any_error_fails_the_block() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE tt (a int)");
    for sql in [
        "COPY nosuch FROM stdin",
        "COPY tt (nosuch) TO stdout",
        "COPY nosuch TO stdout",
        "COPY (SELECT 1/0) TO stdout",
        "COPY tt FROM '/nosuch/file'",
        "COPY tt TO '/nosuch/file'",
        "SELECT 1; COPY nosuch TO stdout",
        "SELECT lo_import('/nosuch/file')",
        "SELECT 1/(a - 1) FROM tt",
        "EXECUTE nosuch",
        "FETCH nosuch",
    ] {
        ok(&mut s, "BEGIN");
        ok(&mut s, "INSERT INTO tt VALUES (1)");
        err(&mut s, sql);
        assert!(err(&mut s, "SELECT 1").contains("aborted"), "{sql}");
        ok(&mut s, "COMMIT");
        assert_eq!(one(&mut s, "SELECT count(*) FROM tt"), "0", "{sql}");
    }
    assert!(parse_describe_execute(&mut s, "selct").error.is_some());
    ok(&mut s, "BEGIN");
    ok(&mut s, "INSERT INTO tt VALUES (2)");
    ok(&mut s, "COMMIT");
    assert_eq!(one(&mut s, "SELECT count(*) FROM tt"), "1");
}

/// The settings the connection keeps beside the engine.
#[test]
fn a_setting_after_a_comment_is_enforced() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "/* c */ SET statement_timeout = 50");
    err(&mut s, "SELECT pg_sleep(0.3)");
    ok(&mut s, "/* c */ RESET statement_timeout");
    ok(&mut s, "SELECT pg_sleep(0.1)");
}

/// MySQL: a savepoint replaces one of its name, errors are 1305, and a
/// statement that does not parse fails alone.
#[test]
fn mysql_keeps_its_own_rules() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "CREATE TABLE tt (a int)");
    let count = "SELECT count(*) FROM tt";
    exec_ok(&mut s, "SAVEPOINT s");
    let gone = |s: &mut _, sql| {
        let e = err_of(s, sql);
        assert_eq!(
            (e.0, e.2.as_str()),
            (1305, "SAVEPOINT s does not exist"),
            "{sql}"
        );
    };
    gone(&mut s, "ROLLBACK TO s");
    exec_ok(&mut s, "SET TRANSACTION ISOLATION LEVEL READ COMMITTED");
    exec_ok(&mut s, "BEGIN");
    exec_ok(&mut s, "SAVEPOINT s");
    exec_ok(&mut s, "SAVEPOINT s");
    exec_ok(&mut s, "RELEASE SAVEPOINT s");
    gone(&mut s, "ROLLBACK TO s");
    exec_ok(&mut s, "ROLLBACK");
    exec_ok(&mut s, "BEGIN");
    exec_ok(&mut s, "SAVEPOINT s");
    exec_ok(&mut s, "INSERT INTO tt VALUES (1)");
    exec_ok(&mut s, "SAVEPOINT s");
    exec_ok(&mut s, "INSERT INTO tt VALUES (2)");
    exec_ok(&mut s, "RELEASE SAVEPOINT s");
    gone(&mut s, "ROLLBACK TO s");
    err_of(&mut s, "selct");
    exec_ok(&mut s, "COMMIT AND CHAIN");
    assert_eq!(query_scalar(&mut s, count), "2");
    exec_ok(&mut s, "INSERT INTO tt VALUES (3)");
    exec_ok(&mut s, "/* c */ ROLLBACK AND CHAIN");
    exec_ok(&mut s, "INSERT INTO tt VALUES (4)");
    exec_ok(&mut s, "ROLLBACK");
    assert_eq!(query_scalar(&mut s, count), "2");
}
