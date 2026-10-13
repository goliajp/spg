//! 9.2.0 — a `LANGUAGE sql` body's reg* constants are resolved when the
//! function is made. PostgreSQL 18.6 analyses the body at CREATE FUNCTION,
//! and the relation `nextval`, `currval` and `setval` name, and a
//! `'x'::regclass` or `'x'::regtype`, are read there: one that names
//! nothing is refused under its literal in the statement, quoted body or
//! dollar-quoted. SPG made the function. A PL/pgSQL body, a name in a
//! parameter, and `check_function_bodies = off` are not checked.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::ok;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_sql_body_names_relations_that_exist() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, code, message, literal) in [
        (
            "CREATE FUNCTION a1() RETURNS bigint LANGUAGE sql AS 'SELECT nextval(''sq'')'",
            "42P01",
            "relation \"sq\" does not exist",
            "''sq''",
        ),
        (
            "CREATE FUNCTION a2() RETURNS bigint LANGUAGE sql AS 'SELECT currval(''sq'')'",
            "42P01",
            "relation \"sq\" does not exist",
            "''sq''",
        ),
        (
            "CREATE FUNCTION a3() RETURNS oid LANGUAGE sql AS 'SELECT ''nosuch''::regclass::oid'",
            "42P01",
            "relation \"nosuch\" does not exist",
            "''nosuch''",
        ),
        (
            "CREATE FUNCTION a4() RETURNS text LANGUAGE sql AS 'SELECT ''nosuch''::regtype::text'",
            "42704",
            "type \"nosuch\" does not exist",
            "''nosuch''",
        ),
        (
            "CREATE FUNCTION a5() RETURNS bigint LANGUAGE sql AS 'SELECT setval(''sq'', 5)'",
            "42P01",
            "relation \"sq\" does not exist",
            "''sq''",
        ),
        (
            "CREATE FUNCTION a8() RETURNS bigint LANGUAGE sql AS $$ SELECT nextval('public.sq') $$",
            "42P01",
            "relation \"public.sq\" does not exist",
            "'public.sq'",
        ),
        (
            "CREATE FUNCTION a9() RETURNS bigint LANGUAGE sql AS $$\n  SELECT 1;\n  SELECT nextval('sq') $$",
            "42P01",
            "relation \"sq\" does not exist",
            "'sq'",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(message), "{sql}");
        let at = sql[..sql.find(literal).unwrap()].chars().count() + 1;
        assert_eq!(field(&e.body, b'P'), Some(at.to_string()), "{sql}");
    }
    for sql in [
        "CREATE FUNCTION a6(n text) RETURNS bigint LANGUAGE sql AS 'SELECT nextval(n)'",
        "CREATE FUNCTION a7() RETURNS bigint LANGUAGE plpgsql AS $$ BEGIN RETURN nextval('sq'); END $$",
        "CREATE SEQUENCE sq",
        "CREATE FUNCTION c1() RETURNS bigint LANGUAGE sql AS 'SELECT nextval(''sq'')'",
        "CREATE FUNCTION c2() RETURNS oid LANGUAGE sql AS 'SELECT ''sq''::regclass::oid'",
        "SET check_function_bodies = off",
        "CREATE FUNCTION b1() RETURNS bigint LANGUAGE sql AS 'SELECT nextval(''nosuch'')'",
    ] {
        ok(&mut s, sql);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
