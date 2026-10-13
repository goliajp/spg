//! 9.2.0 — a character that starts no token in a PL/pgSQL body, or a
//! string it leaves open, is reported as PostgreSQL 18.6 words it and
//! where it points: `syntax error at or near "{"` under the character.
//! SPG reported `plpgsql body lex error: unknown char '{' at byte 37` and
//! pointed at the start of the body.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_body_that_does_not_lex_is_a_syntax_error_where_it_fails() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, message, at) in [
        (
            "DO $$ DECLARE v int; BEGIN {body}; END $$",
            "syntax error at or near \"{\"",
            "{",
        ),
        (
            "CREATE FUNCTION lx() RETURNS int LANGUAGE plpgsql AS $$\nBEGIN\n  RETURN 1 # 2 ~ {;\nEND $$",
            "syntax error at or near \"{\"",
            "{",
        ),
        (
            "DO $$ BEGIN RAISE NOTICE 'x' } END $$",
            "syntax error at or near \"}\"",
            "}",
        ),
        (
            "DO $$ BEGIN RAISE NOTICE 'unterminated; END $$",
            "unterminated quoted string at or near \"'unterminated; END \"",
            "'unterminated",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42601"), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(message), "{sql}");
        let p = sql.find(at).map(|i| sql[..i].chars().count() + 1);
        assert_eq!(field(&e.body, b'P'), p.map(|p| p.to_string()), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
