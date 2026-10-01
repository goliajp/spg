//! 9.2.0 — a table, view or materialized view has a row type of its name.
//!
//! `pg_class.reltype` was 0 and `pg_type` listed none, so `'t'::regtype`
//! said the type does not exist, `pg_typeof(t)` over a table's row said
//! `record`, and a type could be created under a table's name (or a
//! table under a type's). Expected values are PostgreSQL 18.6's for the
//! same statements.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_relation_has_a_row_type_of_its_name() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t87 (a int, b text)",
        "CREATE VIEW v87 AS SELECT a FROM t87",
        "CREATE MATERIALIZED VIEW m87 AS SELECT 1 AS k",
        "CREATE SEQUENCE q87",
        "CREATE SCHEMA s87",
        "CREATE TABLE s87.w (x int)",
        "INSERT INTO t87 VALUES (1, 'x')",
        "INSERT INTO s87.w VALUES (5)",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT c.relname, t.typname, t.typtype, t.typrelid = c.oid, \
                 t.typnamespace = c.relnamespace, t.typlen, t.typcategory \
                 FROM pg_class c JOIN pg_type t ON t.oid = c.reltype \
                 WHERE c.relname IN ('t87', 'v87', 'm87', 'w') ORDER BY 1",
                "m87|m87|c|t|t|-1|C,t87|t87|c|t|t|-1|C,v87|v87|c|t|t|-1|C,w|w|c|t|t|-1|C",
            ),
            ("SELECT reltype FROM pg_class WHERE relname = 'q87'", "0"),
            (
                "SELECT 't87'::regtype, 'v87'::regtype, 's87.w'::regtype",
                "t87|v87|s87.w",
            ),
            (
                "SELECT format_type('t87'::regtype, NULL), format_type('s87.w'::regtype, NULL)",
                "t87|s87.w",
            ),
            (
                "SELECT pg_typeof(t87), pg_typeof(tt) FROM t87, t87 tt",
                "t87|t87",
            ),
            ("SELECT pg_typeof(v87) FROM v87", "v87"),
            ("SELECT pg_typeof(m87) FROM m87", "m87"),
            ("SELECT pg_typeof(c) FROM (SELECT 1 AS a) c", "record"),
            (
                "WITH w AS (SELECT 1 AS a) SELECT pg_typeof(w) FROM w",
                "record",
            ),
            (
                "WITH t87 AS (SELECT 1 AS a) SELECT pg_typeof(t87) FROM t87",
                "record",
            ),
            // a column of the name comes first
            (
                "SELECT pg_typeof(x) FROM t87 x JOIN s87.w y ON true",
                "integer",
            ),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "SET search_path = s87, public");
    assert_eq!(one(&mut s, "SELECT 'w'::regtype"), "w");
    ok(&mut s, "RESET search_path");
    ok(&mut s, "CREATE TEMP TABLE tt87 (z int)");
    ok(&mut s, "INSERT INTO tt87 VALUES (1)");
    assert_eq!(
        one(&mut s, "SELECT pg_typeof(tt87), 'tt87'::regtype FROM tt87"),
        "tt87|tt87"
    );
    ok(&mut s, "ALTER TABLE t87 RENAME TO t87r");
    assert_eq!(
        one(
            &mut s,
            "SELECT typname FROM pg_type WHERE typrelid = 't87r'::regclass"
        ),
        "t87r"
    );
    assert_eq!(one(&mut s, "SELECT pg_typeof(t87r) FROM t87r"), "t87r");
    // an alias the last statement read names nothing in the next
    let e = err(&mut s, "SELECT pg_typeof(t87r)");
    assert!(e.starts_with("42703 column \"t87r\" does not exist"), "{e}");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_type_and_a_relation_cannot_share_a_name() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE r1 (a int)",
        "CREATE VIEW r2 AS SELECT 1",
        "CREATE MATERIALIZED VIEW r3 AS SELECT 1",
        "CREATE SEQUENCE q1",
        "CREATE DOMAIN d1 AS int",
        "CREATE TYPE e1 AS ENUM ('a')",
        "CREATE TYPE c1 AS (a int)",
        // a sequence has no row type
        "CREATE TYPE q1 AS ENUM ('a')",
        "CREATE SEQUENCE q2",
        "CREATE DOMAIN q2 AS int",
        "CREATE SEQUENCE q4",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "CREATE DOMAIN r1 AS int",
            "42710 type \"r1\" already exists",
        ),
        (
            "CREATE TYPE r1 AS (a int)",
            "42710 type \"r1\" already exists",
        ),
        (
            "CREATE TYPE r2 AS ENUM ('a')",
            "42710 type \"r2\" already exists",
        ),
        (
            "CREATE TYPE r3 AS ENUM ('a')",
            "42710 type \"r3\" already exists",
        ),
        (
            "CREATE DOMAIN d1 AS int",
            "42710 type \"d1\" already exists",
        ),
        (
            "CREATE DOMAIN c1 AS int",
            "42710 type \"c1\" already exists",
        ),
        ("CREATE TYPE q3 AS (a int)", ""),
        (
            "CREATE TABLE d1 (a int)",
            "42710 type \"d1\" already exists",
        ),
        (
            "CREATE VIEW e1 AS SELECT 1",
            "42710 type \"e1\" already exists",
        ),
        (
            "CREATE MATERIALIZED VIEW e1 AS SELECT 1",
            "42710 type \"e1\" already exists",
        ),
        ("CREATE SEQUENCE e1", "42710 type \"e1\" already exists"),
        (
            "CREATE TABLE c1 (a int)",
            "42P07 relation \"c1\" already exists",
        ),
        (
            "ALTER TABLE r1 RENAME TO e1",
            "42710 type \"e1\" already exists",
        ),
        (
            "ALTER VIEW r2 RENAME TO e1",
            "42710 type \"e1\" already exists",
        ),
        (
            "ALTER TYPE e1 RENAME TO r1",
            "42710 type \"r1\" already exists",
        ),
        (
            "ALTER TYPE e1 RENAME TO r2",
            "42710 type \"r2\" already exists",
        ),
    ] {
        if want.is_empty() {
            ok(&mut s, sql);
            continue;
        }
        let e = err(&mut s, sql);
        assert!(e.starts_with(want), "{sql}: {e}");
    }
    // a composite type is a relation itself
    let e = err(&mut s, "CREATE TYPE q4 AS (a int)");
    assert!(e.starts_with("42P07 relation \"q4\" already exists"), "{e}");
    child.kill().unwrap();
    child.wait().unwrap();
}
