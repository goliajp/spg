//! 9.2.0 — a name written with a schema is looked up through it only by a
//! role holding USAGE on it, and an unqualified name never resolves into a
//! schema the role cannot use, for functions, sequences, types and the
//! reg* names as for tables, as on PostgreSQL.
//!
//! Only a table's schema was asked: a role without USAGE on `s8` called
//! `s8.f`, drew from `s8.q`, cast to `s8.d` and inserted into `s8.t`.
//! Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{err, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const DENIED: &str = "42501 permission denied for schema s8";

fn schema_s8(s: &mut std::net::TcpStream) {
    for sql in [
        "CREATE ROLE ck",
        "CREATE SCHEMA s8",
        "CREATE SEQUENCE s8.q",
        "CREATE TABLE s8.t (a int)",
        "CREATE FUNCTION s8.f(int) RETURNS int LANGUAGE sql AS 'SELECT $1'",
        "CREATE DOMAIN s8.d AS int",
        "CREATE TYPE s8.e AS ENUM ('x')",
        "GRANT ALL ON SEQUENCE s8.q TO ck",
        "GRANT ALL ON TABLE s8.t TO ck",
        "SET ROLE ck",
    ] {
        ok(s, sql);
    }
}

#[test]
fn a_name_written_with_the_schema_needs_usage_on_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    schema_s8(&mut s);
    for sql in [
        "SELECT s8.f(1)",
        "SELECT nextval('s8.q')",
        "SELECT 's8.t'::regclass",
        "SELECT 's8.f(int)'::regprocedure",
        "SELECT 's8.d'::regtype",
        "SELECT 1::s8.d",
        "SELECT 'x'::s8.e",
        "SELECT ARRAY['x']::s8.e[]",
        "SELECT * FROM s8.t",
        "INSERT INTO s8.t VALUES (1)",
        "SELECT has_table_privilege('s8.t', 'select')",
        "SELECT has_sequence_privilege('s8.q', 'usage')",
        "SELECT has_function_privilege('s8.f(int)', 'execute')",
        "SELECT has_type_privilege('s8.d', 'usage')",
    ] {
        assert_eq!(err(&mut s, sql), DENIED, "{sql}");
    }
    assert_eq!(
        one(&mut s, "SELECT 'pg_catalog.pg_class'::regclass"),
        "pg_class"
    );
    // a column's type, where the role may create the table
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "CREATE SCHEMA cs AUTHORIZATION ck");
    ok(&mut s, "SET ROLE ck");
    ok(&mut s, "CREATE TABLE cs.t2 (a int)");
    for sql in [
        "CREATE TABLE cs.t (a s8.d)",
        "ALTER TABLE cs.t2 ADD COLUMN b s8.d",
    ] {
        assert_eq!(err(&mut s, sql), DENIED, "{sql}");
    }
    assert_eq!(
        err(&mut s, "SELECT 'nosuch.t'::regclass"),
        "42P01 relation \"nosuch.t\" does not exist"
    );
    let _ = child.kill();
}

#[test]
fn an_unqualified_name_skips_a_schema_the_role_cannot_use() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    schema_s8(&mut s);
    ok(&mut s, "SET search_path = s8, public");
    assert_eq!(one(&mut s, "SELECT current_schemas(false)"), "{public}");
    assert_eq!(one(&mut s, "SELECT current_schema()"), "public");
    for (sql, want) in [
        ("SELECT f(1)", "42883 function f(integer) does not exist"),
        ("SELECT nextval('q')", "42P01 relation \"q\" does not exist"),
        ("SELECT * FROM t", "42P01 relation \"t\" does not exist"),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    // another session's grant reaches this one's next statement
    let mut admin = reconnect(&dir);
    ok(&mut admin, "GRANT USAGE ON SCHEMA s8 TO ck");
    assert_eq!(one(&mut s, "SELECT current_schemas(false)"), "{s8,public}");
    assert_eq!(
        one(&mut s, "SELECT f(1), nextval('q'), s8.f(2), 1::s8.d"),
        "1|1|2|1"
    );
    ok(&mut admin, "REVOKE USAGE ON SCHEMA s8 FROM ck");
    assert_eq!(err(&mut s, "SELECT s8.f(1)"), DENIED);
    let _ = child.kill();
}
