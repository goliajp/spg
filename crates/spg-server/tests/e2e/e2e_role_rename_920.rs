//! 9.2.0 — `ALTER ROLE … RENAME TO` renames the role.
//!
//! It answered `ALTER ROLE` and changed nothing. The role is now renamed,
//! and everything that named it names the new name: what it owns, what it
//! was granted, its memberships, its default privileges, its settings and
//! the policies that apply to it. Expected values are PostgreSQL 18.6's for
//! the same statements; each is read live, after a kill, and after a
//! checkpoint and a kill.

use crate::e2e_drop_column_920::{across_restarts, err, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_renamed_role_keeps_what_it_owns_and_holds() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE ra",
        "CREATE ROLE rc",
        "CREATE TABLE t71 (a int)",
        "CREATE TABLE t72 (a int)",
        "ALTER TABLE t71 OWNER TO ra",
        "GRANT SELECT (a) ON t72 TO ra",
        "GRANT rc TO ra",
        "CREATE ROLE rd",
        "GRANT ra TO rd",
        "CREATE SCHEMA s71c AUTHORIZATION ra",
        "ALTER ROLE ra SET work_mem = '8MB'",
        "CREATE FUNCTION f71() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "ALTER FUNCTION f71() OWNER TO ra",
        "CREATE SEQUENCE q71",
        "ALTER SEQUENCE q71 OWNER TO ra",
        "CREATE VIEW v71 AS SELECT 1 AS x",
        "ALTER VIEW v71 OWNER TO ra",
        "CREATE POLICY p71 ON t72 TO ra USING (true)",
        "CREATE TABLE tr (r regrole)",
        "INSERT INTO tr VALUES ('ra')",
        "ALTER ROLE ra RENAME TO rb",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT string_agg(rolname, ',' ORDER BY rolname) FROM pg_roles \
                 WHERE rolname IN ('ra', 'rb')",
                "rb",
            ),
            (
                "SELECT tableowner FROM pg_tables WHERE tablename = 't71'",
                "rb",
            ),
            (
                "SELECT nspowner::regrole FROM pg_namespace WHERE nspname = 's71c'",
                "rb",
            ),
            ("SELECT pg_has_role('rb', 'rc', 'MEMBER')", "t"),
            ("SELECT pg_has_role('rd', 'rb', 'MEMBER')", "t"),
            (
                "SELECT setconfig FROM pg_db_role_setting WHERE setrole = 'rb'::regrole",
                "{work_mem=8MB}",
            ),
            (
                "SELECT proowner::regrole FROM pg_proc WHERE proname = 'f71'",
                "rb",
            ),
            (
                "SELECT relowner::regrole FROM pg_class WHERE relname IN ('q71', 'v71') \
                 ORDER BY relname",
                "rb,rb",
            ),
            (
                "SELECT roles FROM pg_policies WHERE policyname = 'p71'",
                "{rb}",
            ),
            (
                "SELECT has_column_privilege('rb', 't72', 'a', 'SELECT')",
                "t",
            ),
            ("SELECT r FROM tr", "rb"),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
    });
    let mut s = reconnect(&dir);
    let me = one(&mut s, "SELECT session_user");
    for (sql, want) in [
        (
            "ALTER ROLE rb RENAME TO rc",
            "42710 role \"rc\" already exists",
        ),
        (
            "ALTER ROLE nope RENAME TO rz",
            "42704 role \"nope\" does not exist",
        ),
        (
            "ALTER ROLE rb RENAME TO pg_x",
            "42939 role name \"pg_x\" is reserved",
        ),
    ] {
        let e = err(&mut s, sql);
        assert!(e.starts_with(want), "{sql}: {e}");
    }
    let e = err(&mut s, "CREATE ROLE rb");
    assert!(e.starts_with("42710 role \"rb\" already exists"), "{e}");
    let e = err(&mut s, &format!("ALTER ROLE {me} RENAME TO someone_else"));
    assert!(e.starts_with("0A000 session user cannot be renamed"), "{e}");
    ok(&mut s, "CREATE ROLE su SUPERUSER");
    ok(&mut s, "SET ROLE su");
    let e = err(&mut s, "ALTER ROLE su RENAME TO su2");
    assert!(e.starts_with("0A000 current user cannot be renamed"), "{e}");
    ok(&mut s, "RESET ROLE");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_renamed_role_keeps_its_grants_and_its_other_objects() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let db = one(&mut s, "SELECT current_database()");
    for sql in [
        "CREATE ROLE ra",
        "CREATE SCHEMA s72",
        "GRANT USAGE ON SCHEMA s72 TO ra",
        "CREATE TABLE t73 (a int)",
        "GRANT SELECT ON t73 TO ra",
        "CREATE FUNCTION f72() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "REVOKE EXECUTE ON FUNCTION f72() FROM PUBLIC",
        "GRANT EXECUTE ON FUNCTION f72() TO ra",
        "CREATE SEQUENCE q72",
        "GRANT USAGE ON SEQUENCE q72 TO ra",
        &format!("GRANT CREATE ON DATABASE {db} TO ra"),
        "CREATE AGGREGATE ag72 (int) (SFUNC = int4pl, STYPE = int)",
        "ALTER AGGREGATE ag72(int) OWNER TO ra",
        "CREATE COLLATION co72 (locale = 'C')",
        "ALTER COLLATION co72 OWNER TO ra",
        "CREATE TEXT SEARCH CONFIGURATION tc72 (COPY = english)",
        "ALTER TEXT SEARCH CONFIGURATION tc72 OWNER TO ra",
        "CREATE CONVERSION cv72 FOR 'LATIN1' TO 'UTF8' FROM iso8859_1_to_utf8",
        "ALTER CONVERSION cv72 OWNER TO ra",
        "ALTER ROLE ra RENAME TO rb",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            format!(
                "SELECT has_schema_privilege('rb', 's72', 'USAGE'), \
                 has_table_privilege('rb', 't73', 'SELECT'), \
                 has_function_privilege('rb', 'f72()', 'EXECUTE'), \
                 has_sequence_privilege('rb', 'q72', 'USAGE'), \
                 has_database_privilege('rb', '{db}', 'CREATE')"
            ),
            "t|t|t|t|t",
        ),
        (
            "SELECT proowner::regrole FROM pg_proc WHERE proname = 'ag72'".into(),
            "rb",
        ),
        (
            "SELECT collowner::regrole FROM pg_collation WHERE collname = 'co72'".into(),
            "rb",
        ),
        (
            "SELECT cfgowner::regrole FROM pg_ts_config WHERE cfgname = 'tc72'".into(),
            "rb",
        ),
        (
            "SELECT conowner::regrole FROM pg_conversion WHERE conname = 'cv72'".into(),
            "rb",
        ),
        (
            "SELECT string_agg(rolname, ',') FROM pg_roles WHERE rolname IN ('ra', 'rb')".into(),
            "rb",
        ),
    ] {
        assert_eq!(one(&mut s, &sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
