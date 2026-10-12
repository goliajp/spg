//! 9.2.0 — a call no function accepts names a bare string literal's type
//! `unknown`, one argument or more, as PostgreSQL 18.6 does: `function
//! g2(unknown) does not exist`. With one literal SPG said `g2(text)`; a
//! built-in that needs a number still reports the literal's input error.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_lone_literal_is_unknown() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE FUNCTION g2(a int, b int) RETURNS int LANGUAGE sql AS 'SELECT a'",
    );
    for (sql, code, msg) in [
        (
            "SELECT g2('x')",
            "42883",
            "function g2(unknown) does not exist",
        ),
        (
            "SELECT nosuchf('x')",
            "42883",
            "function nosuchf(unknown) does not exist",
        ),
        (
            "SELECT g2('x', 'y', 'z')",
            "42883",
            "function g2(unknown, unknown, unknown) does not exist",
        ),
        (
            "SELECT g2(1)",
            "42883",
            "function g2(integer) does not exist",
        ),
        (
            "SELECT abs('x')",
            "22P02",
            "invalid input syntax for type double precision: \"x\"",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
