//! 9.2.0 — a call is checked before the statement runs, as on PostgreSQL:
//! a user function the role may not reach or execute is refused even
//! when no row would call it, and a call that names no function carries
//! PostgreSQL's HINT. A refusal for a schema points at the name written
//! with it, or at the literal naming it. SPG checked each call as it ran,
//! so over an empty table it answered no rows. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

const HINT: &str = "No function matches the given name and argument types. You might need to add explicit type casts.";

#[test]
fn a_call_is_refused_before_any_row_is_read() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE r9 NOLOGIN",
        "CREATE SCHEMA s8",
        "CREATE FUNCTION s8.f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE SCHEMA s9",
        "GRANT USAGE ON SCHEMA s9 TO r9",
        "CREATE FUNCTION s9.g() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "REVOKE EXECUTE ON FUNCTION s9.g() FROM PUBLIC",
        "CREATE TABLE pt9 (a int)",
        "GRANT ALL ON pt9 TO r9",
        "SET ROLE r9",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT 1 FROM pt9 WHERE a = s9.g()",
            "42501 permission denied for function g",
        ),
        (
            "SELECT s9.g() FROM pt9",
            "42501 permission denied for function g",
        ),
        (
            "UPDATE pt9 SET a = s9.g()",
            "42501 permission denied for function g",
        ),
        (
            "DELETE FROM pt9 WHERE a = s9.g()",
            "42501 permission denied for function g",
        ),
        (
            "INSERT INTO pt9 SELECT s9.g() FROM pt9",
            "42501 permission denied for function g",
        ),
        (
            "SELECT 1 FROM pt9 WHERE a = s8.f()",
            "42501 permission denied for schema s8",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "RESET ROLE");
    let _ = child.kill();
}

#[test]
fn a_schema_refusal_points_at_the_name() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE r8 NOLOGIN",
        "CREATE SCHEMA s8",
        "CREATE TABLE s8.t (a int)",
        "CREATE FUNCTION s8.f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE SEQUENCE s8.q",
        "SET ROLE r8",
    ] {
        ok(&mut s, sql);
    }
    for (sql, at) in [
        ("SELECT * FROM s8.t", "s8.t"),
        ("SELECT s8.f()", "s8.f"),
        ("SELECT nextval('s8.q')", "'s8.q'"),
        ("INSERT INTO s8.t VALUES (1)", "s8.t"),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(
            field(&e.body, b'M').as_deref(),
            Some("permission denied for schema s8")
        );
        let want = (sql.find(at).unwrap() + 1).to_string();
        assert_eq!(field(&e.body, b'P'), Some(want), "{sql}");
    }
    ok(&mut s, "RESET ROLE");
    let _ = child.kill();
}

#[test]
fn a_call_that_names_no_function_says_what_to_do() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE SEQUENCE sq3");
    for (sql, msg) in [
        (
            "SELECT nosuch_fn(1)",
            "function nosuch_fn(integer) does not exist",
        ),
        (
            "SELECT upper(1, 2)",
            "function upper(integer, integer) does not exist",
        ),
        (
            "SELECT bool_and(1)",
            "function bool_and(integer) does not exist",
        ),
        (
            "SELECT unnest(1)",
            "function unnest(integer) does not exist",
        ),
        (
            "SELECT * FROM unnest(1)",
            "function unnest(integer) does not exist",
        ),
        (
            "SELECT nosuchwin() OVER ()",
            "function nosuchwin() does not exist",
        ),
        (
            "SELECT setval('sq3', true)",
            "function setval(unknown, boolean) does not exist",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        assert_eq!(field(&e.body, b'H').as_deref(), Some(HINT), "{sql}");
    }
    // naming a function by its signature is not a call: no HINT
    let msgs = query(&mut s, "DROP FUNCTION nosuch_fn(int)");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    assert_eq!(field(&e.body, b'H'), None);
    let _ = child.kill();
}
