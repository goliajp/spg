//! 9.2.0 — a type has privileges: GRANT and REVOKE on it are kept,
//! `pg_type.typacl` shows them, `has_type_privilege` answers from them,
//! and a role without USAGE cannot define anything with the type.
//!
//! GRANT ON TYPE parsed, checked the type existed and kept nothing; the
//! grantees were not even read. Expected values are PostgreSQL 18.6's for
//! the same statements, with its bootstrap role named as this server's.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// `name=typacl` for the types `names` lists, in name order.
fn acls(s: &mut TcpStream, names: &str) -> String {
    one(
        s,
        &format!(
            "SELECT string_agg(typname || '=' || coalesce(typacl::text, 'NULL'), ' ' \
             ORDER BY typname) FROM pg_type WHERE typname IN {names}"
        ),
    )
}

#[test]
fn type_privileges_are_kept_shown_and_checked() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let boot = one(&mut s, "SELECT rolname FROM pg_roles WHERE oid = 10");
    for sql in [
        "CREATE ROLE tl0 SUPERUSER",
        "CREATE ROLE tl1",
        "GRANT CREATE ON SCHEMA public TO tl1",
        "SET ROLE tl0",
        "CREATE TYPE en AS ENUM ('a')",
        "CREATE DOMAIN dm AS int",
        "CREATE TYPE co AS (x int)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        acls(&mut s, "('en', 'dm', 'co')"),
        "co=NULL dm=NULL en=NULL"
    );
    for sql in [
        "GRANT USAGE ON TYPE en TO tl1",
        "REVOKE USAGE ON TYPE dm FROM PUBLIC",
        "GRANT USAGE ON DOMAIN dm TO tl1 WITH GRANT OPTION",
        "GRANT ALL ON TYPE co TO tl1",
        "GRANT USAGE ON TYPE int4 TO tl1",
    ] {
        ok(&mut s, sql);
    }
    let granted = format!(
        "co={{=U/tl0,tl0=U/tl0,tl1=U/tl0}} dm={{tl0=U/tl0,tl1=U*/tl0}} \
         en={{=U/tl0,tl0=U/tl0,tl1=U/tl0}} int4={{=U/{boot},{boot}=U/{boot},tl1=U/{boot}}}"
    );
    assert_eq!(acls(&mut s, "('en', 'dm', 'co', 'int4')"), granted);
    for (sql, code) in [
        ("GRANT SELECT ON TYPE en TO tl1", "0LP01"),
        ("GRANT USAGE ON TYPE _en TO tl1", "0LP01"),
        ("GRANT USAGE ON DOMAIN en TO tl1", "42809"),
        ("GRANT USAGE ON TYPE nosuch TO tl1", "42704"),
    ] {
        let e = err(&mut s, sql);
        assert!(e.starts_with(code), "{sql}: {e}");
    }
    for sql in [
        "ALTER DEFAULT PRIVILEGES REVOKE USAGE ON TYPES FROM PUBLIC",
        "CREATE TYPE en2 AS ENUM ('a')",
        "CREATE DOMAIN dm2 AS int",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        acls(&mut s, "('en2', 'dm2')"),
        "dm2={tl0=U/tl0} en2={tl0=U/tl0}"
    );
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(acls(s, "('en', 'dm', 'co', 'int4')"), granted);
        assert_eq!(acls(s, "('en2', 'dm2')"), "dm2={tl0=U/tl0} en2={tl0=U/tl0}");
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    // a role without USAGE defines nothing with the type, but may cast to it
    ok(&mut s, "SET ROLE tl1");
    for sql in [
        "CREATE TABLE t1 (a en2)",
        "ALTER TABLE t2 ADD COLUMN c dm2",
        "ALTER TABLE t2 ALTER COLUMN b TYPE dm2",
        "CREATE TYPE c2 AS (x en2)",
        "CREATE DOMAIN d2 AS dm2",
        "CREATE FUNCTION f1(en2) RETURNS int LANGUAGE sql AS 'select 1'",
        "CREATE FUNCTION f2() RETURNS dm2 LANGUAGE sql AS 'select 1'",
        "CREATE TABLE t3 AS SELECT 'a'::en2 AS x",
        "GRANT USAGE ON TYPE en2 TO tl1",
    ] {
        if sql.starts_with("ALTER TABLE t2 ADD") {
            ok(&mut s, "CREATE TABLE t2 (a en, b int)");
        }
        let e = err(&mut s, sql);
        assert!(e.starts_with("42501"), "{sql}: {e}");
    }
    assert_eq!(one(&mut s, "SELECT 'a'::en2"), "a");
    ok(&mut s, "GRANT USAGE ON DOMAIN dm TO PUBLIC");
    assert_eq!(
        one(
            &mut s,
            "SELECT has_type_privilege('en2', 'USAGE')::text || has_type_privilege('en', 'USAGE')::text \
             || has_type_privilege('en2[]', 'USAGE')::text"
        ),
        "falsetruefalse"
    );
    ok(&mut s, "SET ROLE tl0");
    assert_eq!(
        one(
            &mut s,
            "SELECT has_type_privilege('tl1', 'dm', 'USAGE WITH GRANT OPTION')::text \
             || has_type_privilege('tl1', 'en', 'USAGE WITH GRANT OPTION')::text \
             || (has_type_privilege('tl1', 999999, 'USAGE') IS NULL)::text"
        ),
        "truefalsetrue"
    );
    assert_eq!(
        one(&mut s, "SELECT typacl FROM pg_type WHERE typname = 'dm'"),
        "{tl0=U/tl0,tl1=U*/tl0,=U/tl1}"
    );
    // the list follows a new owner
    ok(&mut s, "ALTER TYPE en OWNER TO tl1");
    assert_eq!(
        one(&mut s, "SELECT typacl FROM pg_type WHERE typname = 'en'"),
        "{=U/tl1,tl1=U/tl1}"
    );
    // WITH GRANT OPTION reaches a function's list too
    ok(
        &mut s,
        "CREATE FUNCTION fx() RETURNS int LANGUAGE sql AS 'select 1'",
    );
    ok(
        &mut s,
        "GRANT EXECUTE ON FUNCTION fx() TO tl1 WITH GRANT OPTION",
    );
    assert_eq!(
        one(&mut s, "SELECT proacl FROM pg_proc WHERE proname = 'fx'"),
        "{=X/tl0,tl0=X/tl0,tl1=X*/tl0}"
    );
    // a type made again under a dropped one's name does not inherit its list
    ok(&mut s, "DROP TYPE co");
    ok(&mut s, "CREATE TYPE co AS (x int)");
    assert_eq!(acls(&mut s, "('co')"), "co={tl0=U/tl0}");
    // a superuser holds USAGE on what it neither owns nor was granted
    ok(&mut s, "RESET ROLE");
    let q = format!("SELECT has_type_privilege('{boot}', 'dm2', 'USAGE')");
    assert_eq!(one(&mut s, &q), "t");
    // an array type answers for its element type
    ok(&mut s, "CREATE ROLE tl2");
    ok(&mut s, "REVOKE USAGE ON TYPE int4 FROM PUBLIC");
    assert_eq!(
        one(
            &mut s,
            "SELECT has_type_privilege('tl2', '_int4', 'USAGE')::text \
             || has_type_privilege('tl2', 'int4[]', 'USAGE')::text \
             || has_type_privilege('tl2', 1007, 'USAGE')::text \
             || has_type_privilege('tl1', 1007, 'USAGE')::text"
        ),
        "falsefalsefalsetrue"
    );
    ok(&mut s, "GRANT USAGE ON TYPE int4 TO PUBLIC");
    // a GRANT inside a transaction and one committed beside it both stay
    let mut other = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "BEGIN");
    ok(&mut s, "CREATE TABLE tx1 (a int)");
    ok(&mut other, "GRANT USAGE ON TYPE co TO tl1");
    ok(&mut s, "COMMIT");
    ok(&mut s, "BEGIN");
    ok(&mut s, "GRANT USAGE ON TYPE co TO tl2");
    ok(&mut other, "CREATE TABLE tx2 (a int)");
    ok(&mut s, "COMMIT");
    assert_eq!(
        acls(&mut other, "('co')"),
        "co={tl0=U/tl0,tl1=U/tl0,tl2=U/tl0}"
    );
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
}
