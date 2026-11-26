//! 9.2.0 — a stored tsvector keeps each position's weight across a
//! restart, and text a tsvector cannot be read from is refused as
//! PostgreSQL 18.6 refuses it: SQLSTATE 42601, the caret under the literal.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn stored_weights_survive_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE tw (v tsvector)");
    ok(&mut s, "INSERT INTO tw VALUES ('a:1A,3 b:2B,4 c')");
    let want = "'a':1A,3 'b':2B,4 'c'";
    assert_eq!(one(&mut s, "SELECT v::text FROM tw"), want);
    let child = crate::e2e_drop_column_920::across_restarts(&dir, child, |s| {
        assert_eq!(one(s, "SELECT v::text FROM tw"), want);
        assert_eq!(one(s, "SELECT v @@ 'a:D'::tsquery FROM tw"), "t");
        assert_eq!(one(s, "SELECT ts_filter(v, '{b}')::text FROM tw"), "'b':2B");
    });
    let mut child = child;
    let _ = child.kill();
}

#[test]
fn unreadable_text_is_a_syntax_error_at_the_literal() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, message, at) in [
        (
            "select 1, 'a:0'::tsvector",
            "wrong position info in tsvector: \"a:0\"",
            "11",
        ),
        (
            "select 'a:1Z'::tsvector",
            "syntax error in tsvector: \"a:1Z\"",
            "8",
        ),
        (
            "select E'a\\\\'::tsvector",
            "there is no escaped character: \"a\\\"",
            "8",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42601"), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(message), "{sql}");
        assert_eq!(field(&e.body, b'P').as_deref(), Some(at), "{sql}");
    }
    let _ = child.kill();
}
