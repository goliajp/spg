//! 9.2.0 — CREATEDB, CREATEROLE, REPLICATION, BYPASSRLS, CONNECTION LIMIT
//! and VALID UNTIL are kept, shown and acted on.
//!
//! They were accepted and dropped: pg_roles answered `rolsuper` for four
//! of them, -1 and NULL for the rest, and `CONNECTION LIMIT` after another
//! option was a syntax error. A role with no attribute at all created
//! databases, and any role dropped a database it did not own together with
//! its tables. Expected values are PostgreSQL 18.6's for the same
//! statements.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{err_detail, ok, q, unique_dir};

const ROLES: &str = "SELECT rolname, rolsuper, rolinherit, rolcreaterole, rolcreatedb, \
     rolcanlogin, rolreplication, rolconnlimit, rolvaliduntil, rolbypassrls \
     FROM pg_roles WHERE rolname IN ('s1', 'a1', 'u1') ORDER BY rolname";

#[test]
fn role_attributes_are_kept_and_shown() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE s1 SUPERUSER",
        "CREATE ROLE a1 CREATEDB CREATEROLE REPLICATION BYPASSRLS CONNECTION LIMIT 3 \
         VALID UNTIL '2030-01-01 00:00:00+00' LOGIN",
        "CREATE USER u1 WITH CONNECTION LIMIT 0 VALID UNTIL 'infinity'",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, ROLES),
        [
            "a1|f|t|t|t|t|t|3|2030-01-01 00:00:00+00|t",
            "s1|t|t|f|f|f|f|-1|NULL|f",
            "u1|f|t|f|f|t|f|0|infinity|f",
        ]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT usename, usecreatedb, usesuper, userepl, usebypassrls, valuntil \
             FROM pg_user WHERE usename IN ('a1', 'u1') ORDER BY 1"
        ),
        ["a1|t|f|t|t|2030-01-01 00:00:00+00", "u1|f|f|f|f|infinity"]
    );
    for (sql, want) in [
        (
            "CREATE ROLE b1 CONNECTION LIMIT -2",
            "22023 invalid connection limit: -2",
        ),
        (
            "CREATE ROLE b2 CREATEDB NOCREATEDB",
            "42601 conflicting or redundant options",
        ),
        (
            "CREATE ROLE b3 VALID UNTIL 'garbage'",
            "22007 invalid input syntax for type timestamp with time zone: \"garbage\"",
        ),
        (
            "CREATE ROLE b4 CONNECTION LIMIT 2147483648",
            "42601 syntax error at or near \"2147483648\"",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    for sql in [
        "ALTER ROLE a1 CONNECTION LIMIT -1 VALID UNTIL '2031-06-01'",
        "ALTER ROLE a1 NOCREATEDB NOREPLICATION",
        "ALTER ROLE a1 WITH NOBYPASSRLS NOCREATEROLE",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(
                s,
                "SELECT DISTINCT rolcreaterole, rolcreatedb, rolreplication, rolbypassrls, \
                 rolconnlimit FROM pg_roles WHERE rolname = current_user OR oid = 10"
            ),
            "t|t|t|t|-1"
        );
        assert_eq!(
            ok(s, ROLES),
            [
                "a1|f|t|f|f|t|f|-1|2031-06-01 00:00:00+00|f",
                "s1|t|t|f|f|f|f|-1|NULL|f",
                "u1|f|t|f|f|t|f|0|infinity|f",
            ]
        );
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn only_createdb_creates_and_only_the_owner_drops_a_database() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let me = one(&mut s, "SELECT current_user");
    for sql in ["CREATE ROLE n1", "CREATE ROLE nob", "CREATE DATABASE dbo"] {
        ok(&mut s, sql);
    }
    ok(&mut s, "SET ROLE n1");
    assert_eq!(
        err(&mut s, "CREATE DATABASE dbn"),
        "42501 permission denied to create database"
    );
    assert_eq!(
        err_detail(&mut s, "ALTER ROLE n1 CREATEDB"),
        (
            "42501 permission denied to alter role".into(),
            "Only roles with the CREATEROLE attribute and the ADMIN option on role \"n1\" may alter this role.".into()
        )
    );
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "ALTER ROLE n1 CREATEDB");
    ok(&mut s, "SET ROLE n1");
    ok(&mut s, "CREATE DATABASE dbn");
    ok(&mut s, "RESET ROLE");
    let owners = "SELECT datname, pg_get_userbyid(datdba) FROM pg_database \
                  WHERE datname IN ('dbn', 'dbo') ORDER BY 1";
    let want = [String::from("dbn|n1"), format!("dbo|{me}")];
    let mut child = across_restarts(&dir, child, |s| assert_eq!(ok(s, owners), want));
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "SET ROLE nob");
    for db in ["dbn", "dbo"] {
        assert_eq!(
            err(&mut s, &format!("DROP DATABASE {db}")),
            format!("42501 must be owner of database {db}")
        );
    }
    ok(&mut s, "SET ROLE n1");
    ok(&mut s, "DROP DATABASE dbn");
    ok(&mut s, "RESET ROLE");
    assert_eq!(ok(&mut s, owners), [format!("dbo|{me}")]);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn bypassrls_is_the_roles_own_and_row_security_off_refuses() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE rt (a int, o text)",
        "INSERT INTO rt VALUES (1, 'x'), (2, 'y')",
        "CREATE TABLE plain (a int)",
        "INSERT INTO plain VALUES (1), (2)",
        "ALTER TABLE rt ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY p ON rt USING (o = 'x')",
        "CREATE ROLE n1",
        "CREATE ROLE a1 BYPASSRLS",
        "GRANT SELECT, INSERT, UPDATE, DELETE ON rt, plain TO n1, a1",
        "GRANT a1 TO n1",
    ] {
        ok(&mut s, sql);
    }
    let count = |s: &mut std::net::TcpStream, role: &str| {
        ok(s, &format!("SET ROLE {role}"));
        let n = one(s, "SELECT count(*) FROM rt");
        ok(s, "RESET ROLE");
        n
    };
    // the attribute is a1's own: n1, a member of a1, is still filtered
    assert_eq!(count(&mut s, "n1"), "1");
    assert_eq!(count(&mut s, "a1"), "2");
    ok(&mut s, "SET row_security = off");
    assert_eq!(count(&mut s, "a1"), "2");
    ok(&mut s, "SET ROLE n1");
    assert_eq!(one(&mut s, "SELECT count(*) FROM plain"), "2");
    let refused = "42501 query would be affected by row-level security policy for table \"rt\"";
    for sql in [
        "SELECT count(*) FROM rt",
        "SELECT count(*) FROM plain JOIN rt USING (a)",
        "UPDATE rt SET a = a",
        "DELETE FROM rt",
        "INSERT INTO rt VALUES (3, 'x')",
    ] {
        assert_eq!(q(&mut s, sql).unwrap_err(), refused, "{sql}");
    }
    ok(&mut s, "SET row_security = on");
    assert_eq!(
        one(&mut s, "SELECT count(*) FROM plain JOIN rt USING (a)"),
        "1"
    );
    ok(&mut s, "UPDATE rt SET a = a");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// `ALTER DATABASE … OWNER TO` answered success and changed nothing.
#[test]
fn a_databases_owner_changes_as_postgresql_allows() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let me = one(&mut s, "SELECT current_user");
    for sql in [
        "CREATE ROLE own CREATEDB",
        "CREATE ROLE own2",
        "CREATE ROLE nob",
        "CREATE ROLE nocdb",
        "GRANT own2 TO own",
        "GRANT own2 TO nocdb",
        "SET ROLE own",
        "CREATE DATABASE dba",
        "RESET ROLE",
    ] {
        ok(&mut s, sql);
    }
    let owner = "SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = 'dba'";
    for (role, sql, want) in [
        (
            "nob",
            "ALTER DATABASE dba OWNER TO nob",
            "42501 must be owner of database dba",
        ),
        (
            "own",
            "ALTER DATABASE dba OWNER TO nob",
            "42501 must be able to SET ROLE \"nob\"",
        ),
        (
            "own",
            "ALTER DATABASE nosuchdb OWNER TO own",
            "3D000 database \"nosuchdb\" does not exist",
        ),
        (
            "own",
            "ALTER DATABASE dba OWNER TO nosuch",
            "42704 role \"nosuch\" does not exist",
        ),
    ] {
        ok(&mut s, &format!("SET ROLE {role}"));
        assert_eq!(err(&mut s, sql), want, "{role}: {sql}");
        ok(&mut s, "RESET ROLE");
    }
    for sql in [
        "SET ROLE own",
        "ALTER DATABASE dba OWNER TO own2",
        "RESET ROLE",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, owner), "own2");
    for sql in ["ALTER DATABASE dba OWNER TO nocdb", "SET ROLE nocdb"] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "ALTER DATABASE dba OWNER TO own2"),
        "42501 permission denied to change owner of database"
    );
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "ALTER DATABASE dba OWNER TO CURRENT_USER");
    let mut child = across_restarts(&dir, child, |s| assert_eq!(one(s, owner), me));
    child.kill().unwrap();
    child.wait().unwrap();
}
