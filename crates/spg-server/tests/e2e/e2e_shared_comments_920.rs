//! 9.2.0 — a database's and a role's comments, which PostgreSQL 18.6 keeps
//! in `pg_shdescription` and reads with `shobj_description`. SPG stored a
//! database's and dropped a role's, and answered NULL to both; `postgres`
//! describes itself until a COMMENT replaces it, a renamed database keeps
//! its comment, and COMMENT ON ROLE wants CREATEROLE and the ADMIN option
//! on the role. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::{err, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn shared_objects_keep_their_comments() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let db = |name: &str| {
        format!(
            "SELECT shobj_description(oid, 'pg_database') FROM pg_database WHERE datname = '{name}'"
        )
    };
    for sql in [
        "CREATE DATABASE dbx",
        "COMMENT ON DATABASE dbx IS 'x db'",
        "ALTER DATABASE dbx RENAME TO dby",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(rows(&mut s, &db("dby")), "x db\n");
    assert_eq!(
        rows(
            &mut s,
            "SELECT description FROM pg_shdescription d JOIN pg_database b ON b.oid = d.objoid \
             WHERE b.datname = 'dby'"
        ),
        "x db\n"
    );
    ok(&mut s, "COMMENT ON DATABASE dby IS NULL");
    assert_eq!(rows(&mut s, &db("dby")), "\n");
    for sql in [
        "CREATE ROLE ra",
        "CREATE ROLE rb",
        "CREATE ROLE rcr CREATEROLE",
        "COMMENT ON ROLE rb IS 'a role'",
        // a dropped object's comments are pruned; a role's stay
        "CREATE TABLE tt (a int)",
        "DROP TABLE tt",
    ] {
        ok(&mut s, sql);
    }
    let role = |name: &str| {
        format!("SELECT shobj_description(oid, 'pg_authid') FROM pg_roles WHERE rolname = '{name}'")
    };
    assert_eq!(rows(&mut s, &role("rb")), "a role\n");
    for (who, sql, detail) in [
        (
            "ra",
            "COMMENT ON ROLE rb IS 'x'",
            "The current user must have the CREATEROLE attribute.",
        ),
        (
            "ra",
            "COMMENT ON ROLE ra IS 'x'",
            "The current user must have the CREATEROLE attribute.",
        ),
        (
            "rcr",
            "COMMENT ON ROLE rb IS 'x'",
            "The current user must have the ADMIN option on role \"rb\".",
        ),
    ] {
        ok(&mut s, &format!("SET ROLE {who}"));
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(
            field(&e.body, b'C').as_deref(),
            Some("42501"),
            "{who} {sql}"
        );
        assert_eq!(field(&e.body, b'D').as_deref(), Some(detail), "{who} {sql}");
        ok(&mut s, "RESET ROLE");
    }
    let e = err(&mut s, "COMMENT ON ROLE nosuch IS 'x'");
    assert!(e.contains("role \"nosuch\" does not exist"), "{e}");
    for sql in ["DROP ROLE rb", "CREATE ROLE rb"] {
        ok(&mut s, sql);
    }
    assert_eq!(rows(&mut s, &role("rb")), "\n");
    child.kill().unwrap();
    child.wait().unwrap();
}
