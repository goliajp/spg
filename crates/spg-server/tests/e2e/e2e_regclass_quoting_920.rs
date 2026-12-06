//! 9.2.0 — a relation name a regclass shows is quoted as an identifier
//! needs: `"T"`, `"Sx"."U v"`, while `plain` stays bare. SPG showed `T`
//! and `Sx.U v`, so a client that pastes the text back into SQL reached
//! another relation or none. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn coalesce_keeps_the_regclass_of_a_relation_oid() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE p (a int) PARTITION BY RANGE (a)");
    ok(
        &mut s,
        "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (0) TO (10)",
    );
    for (sql, want) in [
        (
            "SELECT coalesce(parentrelid, 0) FROM pg_partition_tree('p') ORDER BY level",
            "-\np\n",
        ),
        (
            "SELECT coalesce(NULL::regclass, 0), pg_typeof(coalesce(0, NULL::regclass)), \
             coalesce(NULL::regclass, 0::smallint)",
            "-|regclass|-\n",
        ),
        (
            "SELECT coalesce(NULL::regclass, 1259), coalesce(NULL::regclass, 99999999)",
            "pg_class|99999999\n",
        ),
        (
            "SELECT relid FROM pg_partition_tree('p') WHERE coalesce(parentrelid, 0)::text = '-'",
            "p\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
}

#[test]
fn a_regclass_quotes_the_name_it_shows() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE \"T\" (a int NOT NULL)",
        "CREATE SCHEMA \"Sx\"",
        "CREATE TABLE \"Sx\".\"U v\" (b int)",
        "CREATE TABLE plain (c int)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT '\"T\"'::regclass, '\"T\"'::regclass::oid::regclass, '\"Sx\".\"U v\"'::regclass, 'plain'::regclass, to_regclass('\"T\"')",
            "\"T\"|\"T\"|\"Sx\".\"U v\"|plain|\"T\"\n",
        ),
        (
            "SELECT conrelid::regclass, conname FROM pg_constraint WHERE conrelid = '\"T\"'::regclass",
            "\"T\"|T_a_not_null\n",
        ),
        (
            "SELECT has_table_privilege('\"T\"'::regclass::oid, 'SELECT'), has_table_privilege('\"Sx\".\"U v\"'::regclass::oid, 'SELECT')",
            "t|t\n",
        ),
        (
            "SELECT relname, oid::regclass FROM pg_class WHERE relname IN ('T', 'U v', 'plain') ORDER BY 1",
            "T|\"T\"\nU v|\"Sx\".\"U v\"\nplain|plain\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "SET search_path = \"Sx\", public");
    assert_eq!(rows(&mut s, "SELECT '\"U v\"'::regclass"), "\"U v\"\n");
    child.kill().unwrap();
    child.wait().unwrap();
}
