//! 9.2.0 — the SQL-standard routine bodies, `BEGIN ATOMIC …; END` and
//! `RETURN <expr>`, and a PL/pgSQL body checked at CREATE. The standard
//! bodies were syntax errors, and a simple query split a `BEGIN ATOMIC`
//! body at its own `;`. A PL/pgSQL body that does not parse was made
//! and failed at its first call; it is refused where it is written, as
//! PostgreSQL 18.6 does unless `check_function_bodies` is off. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn routine_bodies_in_every_form() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE k (id int)",
        "CREATE PROCEDURE p(n int) LANGUAGE sql BEGIN ATOMIC \
         INSERT INTO k VALUES (n); INSERT INTO k VALUES (n + 1); END",
        "CALL p(20)",
        "CREATE FUNCTION fa(int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT $1 + 1; END",
        "CREATE FUNCTION fc(n int) RETURNS text LANGUAGE sql BEGIN ATOMIC \
         SELECT CASE WHEN n > 0 THEN 'pos' ELSE 'neg' END; END",
        "CREATE FUNCTION fr(a int, b int) RETURNS int LANGUAGE sql IMMUTABLE RETURN a * b",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT id FROM k ORDER BY id"), "20,21");
    assert_eq!(
        one(&mut s, "SELECT fa(1), fc(1), fc(-1), fr(3, 4)"),
        "2|pos|neg|12"
    );
    for (sql, msg, at) in [
        (
            "CREATE FUNCTION bad() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETRN 1; END $$",
            "syntax error at or near \"RETRN\"",
            "RETRN",
        ),
        (
            "CREATE PROCEDURE bp() LANGUAGE plpgsql AS $$ BEGIN IF THEN END IF; END $$",
            "missing expression at or near \"THEN\"",
            "THEN",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42601"), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        let want = sql[..sql.find(at).unwrap()].chars().count() + 1;
        assert_eq!(field(&e.body, b'P'), Some(want.to_string()), "{sql}");
    }
    // a BEGIN ATOMIC with no END runs out of input, and says so
    let sql = "CREATE FUNCTION fz() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1;";
    let msgs = query(&mut s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    assert_eq!(field(&e.body, b'C').as_deref(), Some("42601"));
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some("syntax error at end of input")
    );
    ok(&mut s, "SET check_function_bodies = off");
    ok(
        &mut s,
        "CREATE FUNCTION bad3() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETRN 1; END $$",
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
