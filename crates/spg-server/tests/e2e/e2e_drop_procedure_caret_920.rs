//! 9.2.0 — a DROP that names no procedure has no caret. PostgreSQL 18.6
//! points at a CALL's procedure when it is not one or names none, and at
//! nothing in a DROP PROCEDURE, a utility statement; SPG drew the CALL's
//! caret in both. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::ok;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn only_a_call_points_at_the_procedure() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE FUNCTION f1() RETURNS int LANGUAGE sql AS 'SELECT 1'",
    );
    for (sql, message, at) in [
        (
            "DROP PROCEDURE lower(text)",
            "lower(text) is not a procedure",
            None,
        ),
        (
            "DROP PROCEDURE nosuch(int)",
            "procedure nosuch(integer) does not exist",
            None,
        ),
        ("DROP PROCEDURE f1()", "f1() is not a procedure", None),
        (
            "CALL nosuch(1)",
            "procedure nosuch(integer) does not exist",
            Some("6"),
        ),
        ("CALL f1()", "f1() is not a procedure", Some("6")),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'M').as_deref(), Some(message), "{sql}");
        assert_eq!(field(&e.body, b'P').as_deref(), at, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
