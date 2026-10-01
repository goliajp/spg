//! 9.2.0 — the object-identifier alias types are column types.
//!
//! `CREATE TABLE t (c regclass)` answered `type "regclass" does not exist`
//! for all eleven of them. A column of one now takes a name or an oid,
//! reads as the name, compares by oid, and keeps its values across a
//! restart from a checkpoint. Expected values are PostgreSQL 18.6's for
//! the same statements.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

#[test]
fn an_object_identifier_column_stores_and_reads_back() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE r71",
        "CREATE TABLE t (c regclass, r regrole, n regnamespace, p regproc, \
         ty regtype, pr regprocedure, o regoperator, cf regconfig)",
        "INSERT INTO t VALUES ('pg_class', 'r71', 'public', 'now', 'int4', 'now()', \
         '+(integer,integer)', 'english')",
        "CREATE TABLE t2 (x int)",
        "ALTER TABLE t ADD COLUMN c2 regclass DEFAULT 't2'",
        "CREATE TABLE tx (c regclass)",
        "INSERT INTO tx SELECT 'pg_class'::regclass",
        "INSERT INTO tx VALUES (1259)",
        "CREATE TABLE td (c regclass DEFAULT 't2', k int)",
        "INSERT INTO td (k) VALUES (1)",
    ] {
        ok(&mut s, sql);
    }
    let types = "SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum) \
                 FROM pg_attribute WHERE attrelid = 't'::regclass AND attnum > 0";
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT c, r, n, p, ty, pr, o, cf, c2 FROM t",
                "pg_class|r71|public|now|integer|now()|+(integer,integer)|english|t2",
            ),
            (
                "SELECT pg_typeof(c), pg_typeof(r), pg_typeof(ty) FROM t",
                "regclass|regrole|regtype",
            ),
            ("SELECT c::oid, ty::oid FROM t", "1259|23"),
            ("SELECT c FROM td", "t2"),
            (
                "SELECT count(*) FROM pg_type WHERE typname IN ('regprocedure', 'regoper', \
                 'regoperator', 'regdictionary', 'regnamespace', 'regrole', 'regcollation')",
                "7",
            ),
            ("SELECT count(*) FROM t WHERE c = 'pg_class'::regclass", "1"),
            ("SELECT count(*) FROM t WHERE c = 1259", "1"),
            (
                "SELECT string_agg(c::text, ',') FROM tx",
                "pg_class,pg_class",
            ),
            (
                types,
                "regclass,regrole,regnamespace,regproc,regtype,regprocedure,\
                 regoperator,regconfig,regclass",
            ),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
    });
    let mut s = connect(&std::fs::read_to_string(dir.join("addr")).unwrap());
    // the defaults came back with the schema
    ok(&mut s, "INSERT INTO td (k) VALUES (2)");
    assert_eq!(
        one(&mut s, "SELECT count(*) FROM td WHERE c = 't2'::regclass"),
        "2"
    );
    ok(&mut s, "UPDATE t SET c = 'pg_type', n = 'pg_catalog'");
    assert_eq!(one(&mut s, "SELECT c, n FROM t"), "pg_type|pg_catalog");
    child.kill().unwrap();
    child.wait().unwrap();
}
