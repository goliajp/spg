//! 9.2.0 — `ALTER DOMAIN d SET SCHEMA s` moves the domain. SPG refused the
//! statement as a syntax error (42601). PostgreSQL 18.6 moves it with its
//! array type and OID; the columns, view, function and constraint over it
//! keep working, and the move survives a restart and the log's replay.
//! An ALTER DOMAIN naming a type that is no domain is refused as on
//! PostgreSQL (42809), where SPG said the type did not exist. Expected
//! values and refusals are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_domain_moves_to_another_schema() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE SCHEMA s2",
        "CREATE DOMAIN d AS int CHECK (VALUE > 0) DEFAULT 7",
        "CREATE TABLE t (a d, b d[])",
        "INSERT INTO t VALUES (1, ARRAY[2]::d[])",
        "CREATE VIEW v AS SELECT a, b FROM t WHERE a > 0",
        "CREATE FUNCTION f(x d) RETURNS d LANGUAGE sql AS 'SELECT x'",
    ] {
        ok(&mut s, sql);
    }
    let before = one(&mut s, "SELECT to_regtype('d')::oid");
    ok(&mut s, "ALTER DOMAIN d SET SCHEMA s");
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT string_agg(n.nspname || '.' || t.typname, ' ' ORDER BY t.typname) \
                 FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace \
                 WHERE t.typname IN ('d', '_d')",
                "s._d s.d",
            ),
            (
                "SELECT string_agg(format_type(atttypid, atttypmod), ' ' ORDER BY attnum) \
                 FROM pg_attribute WHERE attrelid = 't'::regclass AND attnum > 0",
                "s.d s.d[]",
            ),
            ("SELECT f(3)", "3"),
            ("SELECT 5::s.d", "5"),
            (
                "SELECT pg_typeof(a)::text || ' ' || pg_typeof(b)::text FROM v",
                "s.d s.d[]",
            ),
            ("SELECT to_regtype('d') IS NULL", "t"),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
        assert_eq!(one(s, "SELECT to_regtype('s.d')::oid"), before);
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "INSERT INTO t (a) VALUES (DEFAULT)");
    assert_eq!(
        one(&mut s, "SELECT string_agg(a::text, ' ' ORDER BY a) FROM t"),
        "1 7"
    );
    assert!(err(&mut s, "INSERT INTO t VALUES (0)").starts_with("23514 "));
    for (sql, want) in [
        (
            "ALTER DOMAIN d SET SCHEMA s2",
            "42704 type \"d\" does not exist",
        ),
        (
            "ALTER DOMAIN nosuch SET SCHEMA nosuch",
            "42704 type \"nosuch\" does not exist",
        ),
        (
            "ALTER DOMAIN s.d SET SCHEMA nosuch",
            "3F000 schema \"nosuch\" does not exist",
        ),
        (
            "ALTER DOMAIN s.d SET SCHEMA pg_temp",
            "0A000 cannot move objects into or out of temporary schemas",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "ALTER DOMAIN s.d SET SCHEMA s2");
    // already there
    ok(&mut s, "ALTER DOMAIN s2.d SET SCHEMA s2");
    ok(&mut s, "CREATE DOMAIN s.d AS text");
    ok(&mut s, "CREATE TYPE e AS ENUM ('x')");
    for (sql, want) in [
        (
            "ALTER DOMAIN s2.d SET SCHEMA s",
            "42710 type \"d\" already exists in schema \"s\"",
        ),
        ("ALTER DOMAIN e SET SCHEMA s", "42809 e is not a domain"),
        ("ALTER DOMAIN e DROP DEFAULT", "42809 e is not a domain"),
        (
            "ALTER DOMAIN int4 SET SCHEMA s",
            "42809 integer is not a domain",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    // CREATE on the target schema, as its owner
    for sql in [
        "CREATE ROLE r117u LOGIN",
        "CREATE DOMAIN dd AS int",
        "ALTER DOMAIN dd OWNER TO r117u",
        "SET ROLE r117u",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "ALTER DOMAIN dd SET SCHEMA s"),
        "42501 permission denied for schema s"
    );
    ok(&mut s, "RESET ROLE");
    ok(&mut s, "GRANT CREATE ON SCHEMA s TO r117u");
    ok(&mut s, "SET ROLE r117u");
    ok(&mut s, "ALTER DOMAIN dd SET SCHEMA s");
    ok(&mut s, "RESET ROLE");
    assert_eq!(one(&mut s, "SELECT to_regtype('s.dd') IS NOT NULL"), "t");
    child.kill().unwrap();
    child.wait().unwrap();
}
