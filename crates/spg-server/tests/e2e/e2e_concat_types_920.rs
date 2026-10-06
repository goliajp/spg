//! 9.2.0 — `||` has PostgreSQL's result type before any row is read: a
//! string on either side makes text, so writing it into an integer or a
//! date column is refused, an untyped literal beside jsonb is jsonb, and
//! two operands neither of which is a string or an array have no `||` at
//! all. SPG concatenated `5 || 1` to `51`, stored `date || ''` back into
//! the date, and refused a text concatenation only once the integer input
//! failed. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_concatenation_has_postgresqls_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE j1 (a int, b text, c int[], d jsonb, e bytea, f varchar(5), g date)",
        "INSERT INTO j1 VALUES (5, 'x', '{1}', '{\"k\":1}', '\\x01', 'ab', '2020-01-02')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT pg_typeof(a || 'x')::text || ' ' || pg_typeof(c || 2)::text || ' ' || \
             pg_typeof(d || d)::text || ' ' || pg_typeof(e || e)::text || ' ' || \
             pg_typeof(f || 'y')::text FROM j1"
        ),
        "text integer[] jsonb bytea text"
    );
    let hint = "You will need to rewrite or cast the expression.";
    for (sql, msg, h, at) in [
        (
            "UPDATE j1 SET a = a || 'x'",
            "column \"a\" is of type integer but expression is of type text",
            hint,
            "a ||",
        ),
        (
            "UPDATE j1 SET a = 'y' || b",
            "column \"a\" is of type integer but expression is of type text",
            hint,
            "'y'",
        ),
        (
            "UPDATE j1 SET g = g || ''",
            "column \"g\" is of type date but expression is of type text",
            hint,
            "g ||",
        ),
        (
            "UPDATE j1 SET a = c || 3",
            "column \"a\" is of type integer but expression is of type integer[]",
            hint,
            "c ||",
        ),
        (
            "UPDATE j1 SET b = a || 1",
            "operator does not exist: integer || integer",
            "No operator matches the given name and argument types. You might need to add explicit type casts.",
            "||",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        assert_eq!(field(&e.body, b'H').as_deref(), Some(h), "{sql}");
        let want = (sql.find(at).unwrap() + 1).to_string();
        assert_eq!(field(&e.body, b'P'), Some(want), "{sql}");
    }
    for sql in [
        "UPDATE j1 SET c = c || 3",
        "UPDATE j1 SET b = g || '!'",
        "UPDATE j1 SET d = d || '{\"z\":2}'",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT a || '|' || b || '|' || c::text || '|' || d::text FROM j1"
        ),
        "5|2020-01-02!|{1,3}|{\"k\": 1, \"z\": 2}"
    );
    let _ = child.kill();
}
