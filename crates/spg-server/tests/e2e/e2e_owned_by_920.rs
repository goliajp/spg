//! 9.2.0 — `REASSIGN OWNED BY` gives a role's objects to another and
//! `DROP OWNED BY` drops them and revokes what was granted to the role, for
//! a role holding the privileges they require, as on PostgreSQL.
//!
//! Both statements did nothing: the objects kept their owner, or stayed,
//! and a later `DROP ROLE` was refused. Expected values are PostgreSQL
//! 18.6's for the same statements.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const OBJECTS: [&str; 6] = [
    "CREATE TABLE t (a int)",
    "CREATE SEQUENCE q",
    "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
    "CREATE TYPE ty AS ENUM ('a')",
    "CREATE SCHEMA s",
    "CREATE VIEW v AS SELECT 1 AS x",
];

fn owned_by_ro(s: &mut std::net::TcpStream) {
    for sql in [
        "CREATE ROLE ro",
        "CREATE ROLE rn",
        "CREATE ROLE rc",
        "CREATE TABLE other (a int)",
    ]
    .into_iter()
    .chain(OBJECTS)
    {
        ok(s, sql);
    }
    for sql in [
        "ALTER TABLE t OWNER TO ro",
        "ALTER SEQUENCE q OWNER TO ro",
        "ALTER FUNCTION f() OWNER TO ro",
        "ALTER TYPE ty OWNER TO ro",
        "ALTER SCHEMA s OWNER TO ro",
        "ALTER VIEW v OWNER TO ro",
        "GRANT SELECT ON other TO ro",
    ] {
        ok(s, sql);
    }
}

const OWNERS: &str = "SELECT (SELECT string_agg(relname || ':' || relowner::regrole::text, ',' \
                      ORDER BY relname) FROM pg_class WHERE relname IN ('t', 'q', 'v')) || ',' \
                      || (SELECT proowner::regrole::text FROM pg_proc WHERE proname = 'f') || ',' \
                      || (SELECT typowner::regrole::text FROM pg_type WHERE typname = 'ty') || ',' \
                      || (SELECT nspowner::regrole::text FROM pg_namespace WHERE nspname = 's')";

#[test]
fn only_a_role_with_the_privileges_may_reassign_or_drop() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    owned_by_ro(&mut s);
    ok(&mut s, "SET ROLE rc");
    assert_eq!(
        err_detail(&mut s, "REASSIGN OWNED BY ro TO rn"),
        (
            String::from("42501 permission denied to reassign objects"),
            String::from(
                "Only roles with privileges of role \"ro\" may reassign objects owned by it."
            )
        )
    );
    assert_eq!(
        err_detail(&mut s, "DROP OWNED BY ro"),
        (
            String::from("42501 permission denied to drop objects"),
            String::from("Only roles with privileges of role \"ro\" may drop objects owned by it.")
        )
    );
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "GRANT ro TO rc");
    ok(&mut s, "SET ROLE rc");
    assert_eq!(
        err_detail(&mut s, "REASSIGN OWNED BY ro TO rn"),
        (
            String::from("42501 permission denied to reassign objects"),
            String::from("Only roles with privileges of role \"rn\" may reassign objects to it.")
        )
    );
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "GRANT rn TO rc");
    ok(&mut s, "SET ROLE rc");
    // the new owner may not create in `public`
    assert_eq!(
        err(&mut s, "REASSIGN OWNED BY ro TO rn"),
        "42501 permission denied for schema public"
    );
    ok(&mut s, "RESET ROLE");
    assert_eq!(one(&mut s, OWNERS), "q:ro,t:ro,v:ro,ro,ro,ro");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn reassign_gives_and_drop_takes_what_a_role_owns() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    owned_by_ro(&mut s);
    ok(&mut s, "REASSIGN OWNED BY ro TO rn");
    assert_eq!(one(&mut s, OWNERS), "q:rn,t:rn,v:rn,rn,rn,rn");
    // grants stay where they are
    assert_eq!(
        one(
            &mut s,
            "SELECT has_table_privilege('ro', 'other', 'SELECT')"
        ),
        "t"
    );
    ok(&mut s, "REASSIGN OWNED BY rn TO ro");
    ok(&mut s, "CREATE VIEW keep AS SELECT a FROM t");
    assert_eq!(
        err_detail(&mut s, "DROP OWNED BY ro"),
        (
            String::from(
                "2BP01 cannot drop desired object(s) because other objects depend on them"
            ),
            String::from("view keep depends on table t")
        )
    );
    // refused as a whole: nothing it owns was dropped
    assert_eq!(one(&mut s, OWNERS), "q:ro,t:ro,v:ro,ro,ro,ro");
    ok(&mut s, "DROP OWNED BY ro CASCADE");
    for (sql, want) in [
        ("SELECT has_table_privilege('ro', 'other', 'SELECT')", "f"),
        (
            "SELECT count(*) FROM pg_class WHERE relname IN ('t', 'q', 'v', 'keep')",
            "0",
        ),
        ("SELECT count(*) FROM pg_namespace WHERE nspname = 's'", "0"),
        ("SELECT count(*) FROM pg_type WHERE typname = 'ty'", "0"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "DROP ROLE ro");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A role's grants on a type or a view and its default privileges follow it
/// through a rename, and `DROP OWNED` takes them.
#[test]
fn type_view_and_default_grants_follow_the_role() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE ra1",
        "CREATE ROLE rb",
        "CREATE TYPE ty AS ENUM ('a')",
        "GRANT USAGE ON TYPE ty TO ra1",
        "ALTER DEFAULT PRIVILEGES FOR ROLE ra1 GRANT SELECT ON TABLES TO rb",
        "CREATE VIEW vv AS SELECT 1 AS x",
        "GRANT SELECT ON vv TO ra1",
        "ALTER ROLE ra1 RENAME TO ra2",
    ] {
        ok(&mut s, sql);
    }
    let held = "SELECT (SELECT (typacl::text LIKE '%ra2=U/%')::text FROM pg_type \
                WHERE typname = 'ty') || ',' || has_table_privilege('ra2', 'vv', 'SELECT')::text";
    assert_eq!(one(&mut s, held), "true,true");
    assert_eq!(
        one(
            &mut s,
            "SELECT defaclrole::regrole::text FROM pg_default_acl"
        ),
        "ra2"
    );
    ok(&mut s, "DROP OWNED BY ra2");
    assert_eq!(one(&mut s, held), "false,false");
    assert_eq!(one(&mut s, "SELECT count(*) FROM pg_default_acl"), "0");
    ok(&mut s, "DROP ROLE ra2");
    child.kill().unwrap();
    child.wait().unwrap();
}
