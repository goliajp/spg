//! 9.2.0 — a PL/pgSQL body runs any SQL statement, as on PostgreSQL 18.6:
//! CALL, TRUNCATE, SET, LOCK and NOTIFY were refused as syntax errors,
//! since reading a statement as an assignment target first consumed its
//! first word. Inside a body the statement is in a transaction and not at
//! the top level, so LOCK is allowed and VACUUM refused; a transaction
//! command is refused as PG refuses it from a function.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_body_runs_any_statement() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int)",
        "INSERT INTO t VALUES (1)",
        "CREATE PROCEDURE pn(x int) LANGUAGE plpgsql AS $$ BEGIN INSERT INTO t VALUES (x); END $$",
        "DO $$ BEGIN CALL pn(2); END $$",
        "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $$ BEGIN CALL pn(3); RETURN 0; END $$",
        "CREATE PROCEDURE outer_p() LANGUAGE plpgsql AS $$ BEGIN CALL pn(4); END $$",
        "CREATE FUNCTION fc() RETURNS int LANGUAGE plpgsql AS $$ BEGIN COMMIT; RETURN 1; END $$",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(rows(&mut s, "SELECT f()"), "0\n");
    ok(&mut s, "CALL outer_p()");
    assert_eq!(rows(&mut s, "SELECT * FROM t ORDER BY 1"), "1\n2\n3\n4\n");
    ok(&mut s, "DO $$ BEGIN TRUNCATE t; END $$");
    assert_eq!(rows(&mut s, "SELECT count(*) FROM t"), "0\n");
    ok(
        &mut s,
        "DO $$ BEGIN SET search_path = pg_catalog, public; END $$",
    );
    assert_eq!(rows(&mut s, "SHOW search_path"), "pg_catalog, public\n");
    ok(&mut s, "SET search_path = public");
    ok(&mut s, "DO $$ BEGIN LOCK TABLE t; END $$");
    ok(&mut s, "DO $$ BEGIN NOTIFY ch; END $$");
    for (sql, code, msg) in [
        (
            "DO $$ BEGIN VACUUM t; END $$",
            "25001",
            "VACUUM cannot be executed from a function",
        ),
        (
            "DO $$ BEGIN SAVEPOINT s; END $$",
            "0A000",
            "unsupported transaction command in PL/pgSQL",
        ),
        (
            "DO $$ BEGIN START TRANSACTION; END $$",
            "0A000",
            "unsupported transaction command in PL/pgSQL",
        ),
        ("SELECT fc()", "2D000", "invalid transaction termination"),
        (
            "DO $$ BEGIN RETRN 1; END $$",
            "42601",
            "syntax error at or near \"RETRN\"",
        ),
        (
            "DO $$ BEGIN CALL nosuch(1); END $$",
            "42883",
            "procedure nosuch(integer) does not exist",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
    }
    let msgs = query(&mut s, "DO $$ BEGIN CALL nosuch(1); END $$");
    let e = msgs.iter().find(|m| m.ty == b'E').unwrap();
    let context = field(&e.body, b'W').unwrap();
    assert!(context.ends_with("line 1 at CALL"), "{context}");
    child.kill().unwrap();
    child.wait().unwrap();
}
