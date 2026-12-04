//! 9.2.0 — CALL is held to the procedure's EXECUTE privilege and to USAGE
//! on the schema its name is written with, as PostgreSQL holds it. SPG
//! ran any procedure for any role. PostgreSQL 18.6, measured with a role
//! logged in by password: `permission denied for procedure p` (42501)
//! before any argument is evaluated, `permission denied for schema s`
//! for a written schema, a grant through a role the caller belongs to
//! counts, and a CALL inside a procedure body is checked the same way.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_scram_client::scram_login;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_call_needs_execute_and_schema_usage() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE cp1 LOGIN PASSWORD 'cp1-pw'",
        "CREATE ROLE cp2 LOGIN PASSWORD 'cp2-pw'",
        "CREATE ROLE cpg NOLOGIN",
        "GRANT cpg TO cp1",
        "CREATE SCHEMA cps",
        "CREATE TABLE cpt (a int)",
        "GRANT ALL ON cpt TO cp1, cp2",
        "CREATE PROCEDURE p() LANGUAGE sql AS 'SELECT 1'",
        "CREATE PROCEDURE cps.q() LANGUAGE sql AS 'SELECT 1'",
        "CREATE PROCEDURE ins() LANGUAGE sql AS 'INSERT INTO cpt VALUES (1)'",
        "CREATE PROCEDURE pa(x int) LANGUAGE sql AS 'INSERT INTO cpt VALUES (x)'",
        "CREATE PROCEDURE viag() LANGUAGE sql AS 'SELECT 1'",
        "CREATE PROCEDURE outerp() LANGUAGE plpgsql AS $$ BEGIN CALL p(); END $$",
        "CREATE PROCEDURE okp() LANGUAGE sql AS 'INSERT INTO cpt VALUES (7)'",
        "REVOKE EXECUTE ON PROCEDURE p() FROM PUBLIC",
        "REVOKE EXECUTE ON PROCEDURE ins() FROM PUBLIC",
        "REVOKE EXECUTE ON PROCEDURE pa(int) FROM PUBLIC",
        "REVOKE EXECUTE ON PROCEDURE viag() FROM PUBLIC",
        "GRANT EXECUTE ON PROCEDURE viag() TO cpg",
        "GRANT EXECUTE ON PROCEDURE p() TO cp2",
        "GRANT USAGE ON SCHEMA cps TO cp2",
    ] {
        ok(&mut s, sql);
    }
    // SET ROLE is held the same way
    ok(&mut s, "SET ROLE cp1");
    assert_eq!(
        err(&mut s, "CALL ins()"),
        "42501 permission denied for procedure ins"
    );
    ok(&mut s, "RESET ROLE");
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    let mut u = scram_login(&addr, "cp1", "cp1-pw");
    assert_eq!(one(&mut u, "SELECT session_user"), "cp1");
    for (sql, want) in [
        ("CALL p()", "42501 permission denied for procedure p"),
        ("CALL public.p()", "42501 permission denied for procedure p"),
        ("CALL cps.q()", "42501 permission denied for schema cps"),
        ("CALL ins()", "42501 permission denied for procedure ins"),
        ("CALL pa(1/0)", "42501 permission denied for procedure pa"),
        ("CALL pa(5)", "42501 permission denied for procedure pa"),
        ("CALL outerp()", "42501 permission denied for procedure p"),
    ] {
        assert_eq!(err(&mut u, sql), want, "{sql}");
    }
    ok(&mut u, "CALL viag()");
    ok(&mut u, "CALL okp()");
    assert_eq!(one(&mut u, "SELECT string_agg(a::text, ',') FROM cpt"), "7");
    let mut v = scram_login(&addr, "cp2", "cp2-pw");
    for sql in ["CALL p()", "CALL cps.q()", "CALL outerp()"] {
        ok(&mut v, sql);
    }
    assert_eq!(
        err(&mut v, "CALL ins()"),
        "42501 permission denied for procedure ins"
    );
    let _ = child.kill();
}
