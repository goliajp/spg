//! 9.2.0 — what `pg_dump` reads for a partitioned table and a trigger in a
//! schema other than `public`.
//!
//! `pg_get_partkeydef`, a partition's `relpartbound` and `relhastriggers`
//! looked the table up by its bare name, which does not reach another
//! schema: the dump wrote `PARTITION BY ;` and `ATTACH PARTITION … ;`,
//! which do not restore, and left the trigger out. A partition's integer
//! bounds were quoted. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_schemas_partitions_and_triggers_are_where_pg_dump_reads_them() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.part (k int) PARTITION BY RANGE (k)",
        "CREATE TABLE s.part1 PARTITION OF s.part FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE s.t (a int)",
        "CREATE FUNCTION s.tf() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'",
        "CREATE TRIGGER trg BEFORE INSERT ON s.t FOR EACH ROW EXECUTE FUNCTION s.tf()",
    ] {
        ok(&mut s, sql);
    }
    let oid = |s: &mut std::net::TcpStream, rel: &str| {
        one(
            s,
            &format!("SELECT oid FROM pg_class WHERE relname = '{rel}'"),
        )
    };
    // as pg_dump writes it: the oid as a quoted literal
    let p = oid(&mut s, "part");
    assert_eq!(
        one(&mut s, &format!("SELECT pg_get_partkeydef('{p}')")),
        "RANGE (k)"
    );
    let c = oid(&mut s, "part1");
    assert_eq!(
        one(
            &mut s,
            &format!("SELECT pg_get_expr(relpartbound, oid) FROM pg_class WHERE oid = {c}")
        ),
        "FOR VALUES FROM (0) TO (10)"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT relhastriggers FROM pg_class WHERE relname = 't'"
        ),
        "t"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// An inheritance child depends on its parent in `pg_depend`, which is
/// how `pg_dump` orders the parent's CREATE TABLE first; and a default
/// naming a sequence is a default `pg_dump` writes.
#[test]
fn a_dump_creates_a_parent_before_its_child_and_keeps_named_defaults() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.p (a int)",
        "CREATE TABLE s.kid (x int) INHERITS (s.p)",
        "CREATE TABLE p2 (a int)",
        "CREATE TABLE kid2 (x int) INHERITS (p2)",
        "CREATE SEQUENCE s.q",
        "CREATE TABLE s.c (id int, n int)",
        "ALTER TABLE s.c ALTER n SET DEFAULT nextval('s.q')",
    ] {
        ok(&mut s, sql);
    }
    let mut edges = ok(
        &mut s,
        "SELECT objid::regclass, refobjid::regclass, deptype FROM pg_depend \
         WHERE classid = 'pg_class'::regclass AND refclassid = 'pg_class'::regclass \
         AND objid IN ('s.kid'::regclass, 'kid2'::regclass) AND refobjsubid = 0",
    );
    edges.sort();
    assert_eq!(edges, ["kid2|p2|n", "s.kid|s.p|n"]);
    assert_eq!(
        ok(
            &mut s,
            "SELECT relname, relhassubclass FROM pg_class WHERE relname IN ('p', 'p2') ORDER BY 1"
        ),
        ["p|t", "p2|t"]
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT atthasdef FROM pg_attribute WHERE attrelid = 's.c'::regclass AND attname = 'n'"
        ),
        "t"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
