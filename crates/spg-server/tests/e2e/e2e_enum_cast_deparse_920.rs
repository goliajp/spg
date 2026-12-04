//! 9.2.0 — an enum column cast to `text` keeps its cast in a deparsed
//! expression: PostgreSQL 18.6 and SPG 9.1.0 write `f((m)::text)`, and
//! `pg_dump` copies that text. An enum is held as `text`, so the cast looked
//! like one that changes nothing and was dropped, leaving `f(m)`. A domain
//! column cast to its base type is held the same way and is checked beside it.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_enum_columns_cast_to_text_is_kept() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "CREATE TYPE mood AS ENUM ('ok', 'bad')",
        "CREATE DOMAIN dt AS text",
        "CREATE DOMAIN di AS int",
        "CREATE FUNCTION f(text) RETURNS text LANGUAGE sql IMMUTABLE AS 'select $1'",
        "CREATE TABLE t (m mood, x dt, y di, s text)",
        "ALTER TABLE t ADD CONSTRAINT k1 CHECK (f(m::text) <> 'x')",
        "ALTER TABLE t ADD CONSTRAINT k2 CHECK (m::text <> 'x')",
        "ALTER TABLE t ADD CONSTRAINT k3 CHECK (length(m::text) > 0)",
        "ALTER TABLE t ADD CONSTRAINT k4 CHECK (f(x::text) <> 'x')",
        "ALTER TABLE t ADD CONSTRAINT k5 CHECK (f(s::text) <> 'x')",
        "CREATE VIEW tv AS SELECT f(m::text) AS a, m::text AS b, x::text AS c FROM t",
        "ALTER TABLE t ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY p ON t USING (x::text <> 'x')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
             WHERE conrelid = 't'::regclass ORDER BY conname"
        ),
        [
            "CHECK ((f((m)::text) <> 'x'::text))",
            "CHECK (((m)::text <> 'x'::text))",
            "CHECK ((length((m)::text) > 0))",
            "CHECK ((f((x)::text) <> 'x'::text))",
            "CHECK ((f(s) <> 'x'::text))",
        ]
    );
    assert_eq!(
        ok(&mut s, "SELECT pg_get_viewdef('tv'::regclass)"),
        [" SELECT f((m)::text) AS a,\n    (m)::text AS b,\n    (x)::text AS c\n   FROM t;"]
    );
    assert_eq!(
        ok(&mut s, "SELECT qual FROM pg_policies WHERE tablename = 't'"),
        ["((x)::text <> 'x'::text)"]
    );
    // the cast still converts: the row passes the CHECKs and reads back
    ok(&mut s, "INSERT INTO t VALUES ('ok', 'a', 1, 'b')");
    assert_eq!(ok(&mut s, "SELECT f(m::text) FROM t"), ["ok"]);
}

#[test]
fn a_domain_columns_cast_in_a_default_and_an_index_is_kept() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "CREATE DOMAIN dt AS text",
        "CREATE FUNCTION f(text) RETURNS text LANGUAGE sql IMMUTABLE AS 'select $1'",
        "CREATE TABLE g (x dt, s1 text GENERATED ALWAYS AS (f(x::text)) STORED, \
         s2 text GENERATED ALWAYS AS (x::text) STORED)",
        "CREATE INDEX gi ON g ((x::text))",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef \
             WHERE adrelid = 'g'::regclass ORDER BY adnum"
        ),
        ["f((x)::text)", "(x)::text"]
    );
    assert_eq!(
        ok(&mut s, "SELECT pg_get_indexdef('gi'::regclass)"),
        ["CREATE INDEX gi ON public.g USING btree (((x)::text))"]
    );
}
