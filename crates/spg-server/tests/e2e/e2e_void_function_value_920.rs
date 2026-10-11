//! 9.2.0 — a PL/pgSQL function that RETURNS void answers a void value,
//! which is not NULL, as PostgreSQL 18.6 does; a SQL one answers NULL.
//! The PL/pgSQL one answered NULL. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_void_function_answers_void() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE FUNCTION v() RETURNS void LANGUAGE plpgsql AS $$ BEGIN END $$",
    );
    ok(
        &mut s,
        "CREATE FUNCTION vs() RETURNS void LANGUAGE sql AS $$ SELECT 1 $$",
    );
    for (sql, want) in [
        ("SELECT v() IS NULL, vs() IS NULL", "f|t"),
        ("SELECT pg_typeof(v())", "void"),
        ("SELECT v()::text = ''", "t"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
