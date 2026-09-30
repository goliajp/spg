//! 9.2.0 — `SET SCHEMA` moves a view, materialized view, sequence, type or
//! function.
//!
//! SPG answered success and moved nothing. PostgreSQL moves the object,
//! keeps its OID, and whatever refers to it keeps working. Expected values
//! are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

#[test]
fn an_object_moves_to_another_schema() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE TABLE t (id serial, x int)",
        "CREATE VIEW v AS SELECT id, x FROM t",
        "CREATE VIEW vv AS SELECT id, x FROM v",
        "CREATE SEQUENCE sq",
        "CREATE TYPE e AS ENUM ('a', 'b')",
        "CREATE TABLE te (c e)",
        "INSERT INTO te VALUES ('a')",
        "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql AS 'SELECT $1 + 1'",
        "CREATE MATERIALIZED VIEW mv AS SELECT 1 AS a",
    ] {
        ok(&mut s, sql);
    }
    let oids = "SELECT concat_ws(' ', to_regclass(n || 'v')::oid, \
                to_regprocedure(n || 'f(int)')::oid, to_regtype(n || 'e')::oid) \
                FROM (VALUES ($$";
    let before = one(&mut s, &format!("{oids}$$)) AS p(n)"));
    for sql in [
        "ALTER VIEW v SET SCHEMA s2",
        "ALTER SEQUENCE sq SET SCHEMA s2",
        "ALTER TYPE e SET SCHEMA s2",
        "ALTER FUNCTION f(int) SET SCHEMA s2",
        "ALTER MATERIALIZED VIEW mv SET SCHEMA s2",
        // already there
        "ALTER VIEW s2.v SET SCHEMA s2",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT string_agg(relname || ':' || relnamespace::regnamespace, ' ' \
                 ORDER BY relname) FROM pg_class WHERE relname IN ('v', 'vv', 'sq', 'mv')",
                "mv:s2 sq:s2 v:s2 vv:public",
            ),
            ("SELECT count(*) FROM vv", "0"),
            (
                "SELECT pg_get_viewdef('vv')",
                " SELECT id,\n    x\n   FROM s2.v;",
            ),
            (
                "SELECT schemaname FROM pg_sequences WHERE sequencename = 'sq'",
                "s2",
            ),
            ("SELECT c, pg_typeof(c) FROM te", "a|s2.e"),
            ("SELECT 'b'::s2.e", "b"),
            ("SELECT s2.f(1)", "2"),
            ("SELECT * FROM s2.mv", "1"),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
        assert_eq!(one(s, &format!("{oids}s2.$$)) AS p(n)")), before);
    });
    let mut s = connect(&std::fs::read_to_string(dir.join("addr")).unwrap());
    ok(&mut s, "SET search_path TO s2, public");
    assert_eq!(one(&mut s, "SELECT pg_typeof(c) FROM te"), "e");
    ok(&mut s, "RESET search_path");
    for (sql, want) in [
        ("SELECT f(1)", "42883 function f(integer) does not exist"),
        (
            "ALTER SEQUENCE t_id_seq SET SCHEMA s2",
            "0A000 cannot move an owned sequence into another schema",
        ),
        (
            "ALTER VIEW s2.v SET SCHEMA nosch",
            "3F000 schema \"nosch\" does not exist",
        ),
        (
            "ALTER TYPE nope SET SCHEMA s2",
            "42704 type \"nope\" does not exist",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    for sql in [
        "CREATE VIEW v AS SELECT 1 AS z",
        "CREATE TYPE e AS ENUM ('z')",
        "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql AS 'SELECT 0'",
        "CREATE SEQUENCE sq",
        "CREATE MATERIALIZED VIEW mv AS SELECT 2 AS a",
        "CREATE MATERIALIZED VIEW w AS SELECT 2 AS a",
        "CREATE VIEW s2.w AS SELECT 1 AS a",
        "CREATE SEQUENCE os OWNED BY t.x",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT pg_typeof('z'::e)"), "e");
    for (sql, want) in [
        (
            "ALTER VIEW v SET SCHEMA s2",
            "42P07 relation \"v\" already exists in schema \"s2\"",
        ),
        (
            "ALTER TYPE e SET SCHEMA s2",
            "42710 type \"e\" already exists in schema \"s2\"",
        ),
        (
            "ALTER FUNCTION f(int) SET SCHEMA s2",
            "42723 function f(integer) already exists in schema \"s2\"",
        ),
        (
            "ALTER SEQUENCE sq SET SCHEMA s2",
            "42P07 relation \"sq\" already exists in schema \"s2\"",
        ),
        (
            "ALTER MATERIALIZED VIEW mv SET SCHEMA s2",
            "42P07 relation \"mv\" already exists in schema \"s2\"",
        ),
        (
            "ALTER MATERIALIZED VIEW w SET SCHEMA s2",
            "42P07 relation \"w\" already exists in schema \"s2\"",
        ),
        (
            "ALTER SEQUENCE os SET SCHEMA s2",
            "0A000 cannot move an owned sequence into another schema",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
