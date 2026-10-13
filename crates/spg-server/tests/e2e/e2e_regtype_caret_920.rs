//! 9.2.0 — of several string literals cast to a reg* type, the caret of
//! `type "x" does not exist` is under the one that names `x`, as
//! PostgreSQL 18.6 draws it; SPG drew it under the first such literal.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn the_caret_is_under_the_type_that_is_missing() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, at) in [
        ("SELECT 'int4'::regtype, 'nosuch'::regtype", "25"),
        ("SELECT 'nosuch'::regtype, 'int4'::regtype", "8"),
        (
            "SELECT 'int4'::regtype, 'int4'::regtype, 'zz'::regtype",
            "42",
        ),
        ("SELECT 'text'::regtype = 'nosuch'::regtype", "26"),
        ("SELECT 'nosuch', 'nosuch'::regtype", "18"),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42704"), "{sql}");
        assert_eq!(field(&e.body, b'P').as_deref(), Some(at), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
