//! 9.2.0 — a reg* literal in a PL/pgSQL expression whose name does not
//! parse (`'a b'::regclass` is `invalid name syntax`, `'a.b.c.d'::regclass`
//! `improper relation name`) is reported, as PostgreSQL 18.6 reports it,
//! with the expression as the internal query and the literal as its
//! position; SPG gave neither. Expected values are PostgreSQL's.

use crate::e2e_copy_903::ok;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_bad_reg_name_in_a_routine_carries_its_query() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION rf() RETURNS regclass LANGUAGE plpgsql AS $$ BEGIN RETURN 'a b'::regclass; END $$",
        "CREATE FUNCTION r2() RETURNS regclass LANGUAGE plpgsql AS $$ BEGIN RETURN 'a.b.c.d'::regclass; END $$",
        "CREATE FUNCTION r3() RETURNS text LANGUAGE plpgsql AS $$ DECLARE x text; \
         BEGIN x := 'ok' || ('a b'::regclass)::text; RETURN x; END $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, code, p, q) in [
        ("SELECT rf()", "42602", "1", "'a b'::regclass"),
        ("SELECT r2()", "42601", "1", "'a.b.c.d'::regclass"),
        (
            "SELECT r3()",
            "42602",
            "15",
            "x := 'ok' || ('a b'::regclass)::text",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'p').as_deref(), Some(p), "{sql}");
        assert_eq!(field(&e.body, b'q').as_deref(), Some(q), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
