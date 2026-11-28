//! 9.2.0 — a column's `STORAGE` and `COMPRESSION`, written in `CREATE
//! TABLE` or `ADD COLUMN` or set by `ALTER COLUMN`, shown in
//! `pg_attribute.attstorage` and `attcompression` and kept across a
//! restart, so pg_dump writes them back. A type of fixed length is stored
//! only `PLAIN` and takes no compression; `SET STORAGE` reaches the
//! inheritance children unless `ONLY` is written, `SET COMPRESSION` does
//! not; a child and an `INCLUDING STORAGE` / `INCLUDING COMPRESSION` copy
//! take the column's. SPG accepted both `SET`s and dropped them, refused
//! the clauses in a column definition, and answered `ALTER TABLE` on a
//! missing table with success. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const SHOWN: &str = "SELECT string_agg(attrelid::regclass::text || '.' || attname || ':' \
                     || attstorage::text || coalesce(nullif(attcompression::text, ''), '-'), \
                     ' ' ORDER BY attrelid::regclass::text, attnum) FROM pg_attribute \
                     WHERE attrelid IN ('s1'::regclass, 's2'::regclass, 'l1'::regclass, \
                     'l2'::regclass, 's4'::regclass) AND attnum > 0";

const WANT: &str = "l1.a:p- l1.b:x- l1.c:m- l1.d:x- l1.e:x- l1.f:x- \
                    l2.a:p- l2.b:mp l2.c:m- l2.d:e- l2.e:m- l2.f:mp \
                    s1.a:p- s1.b:mp s1.c:m- s1.d:e- s1.e:m- s1.f:mp \
                    s2.a:p- s2.b:m- s2.c:m- s2.d:el s2.e:x- s2.f:mp \
                    s4.m:p- s4.d:ml s4.j:e-";

#[test]
fn a_columns_storage_and_compression_are_kept() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE s1 (a int, b text, c numeric, d text STORAGE EXTERNAL COMPRESSION lz4, e int[])",
    );
    ok(&mut s, "CREATE TABLE s2 () INHERITS (s1)");
    ok(&mut s, "ALTER TABLE s1 ALTER COLUMN b SET STORAGE MAIN");
    let plain = "0A000 column data type integer can only have storage PLAIN";
    assert_eq!(
        err(&mut s, "ALTER TABLE s1 ALTER COLUMN a SET STORAGE EXTENDED"),
        plain
    );
    ok(&mut s, "ALTER TABLE s1 ALTER COLUMN a SET STORAGE PLAIN");
    ok(&mut s, "ALTER TABLE s1 ALTER COLUMN c SET STORAGE PLAIN");
    assert_eq!(
        err(&mut s, "ALTER TABLE s1 ALTER COLUMN b SET STORAGE bogus"),
        "22023 invalid storage type \"bogus\""
    );
    ok(&mut s, "ALTER TABLE s1 ALTER COLUMN b SET COMPRESSION pglz");
    assert_eq!(
        err(&mut s, "ALTER TABLE s1 ALTER COLUMN a SET COMPRESSION pglz"),
        "0A000 column data type integer does not support compression"
    );
    assert_eq!(
        err(&mut s, "ALTER TABLE s1 ALTER COLUMN b SET COMPRESSION zstd"),
        "22023 invalid compression method \"zstd\""
    );
    ok(
        &mut s,
        "ALTER TABLE ONLY s1 ALTER COLUMN e SET STORAGE MAIN",
    );
    ok(&mut s, "ALTER TABLE s1 ALTER COLUMN c SET STORAGE DEFAULT");
    ok(
        &mut s,
        "ALTER TABLE s1 ALTER COLUMN d SET COMPRESSION DEFAULT",
    );
    ok(
        &mut s,
        "ALTER TABLE s1 ADD COLUMN f text STORAGE MAIN COMPRESSION pglz",
    );
    assert_eq!(
        err(&mut s, "ALTER TABLE s1 ADD COLUMN g int STORAGE MAIN"),
        plain
    );
    assert_eq!(
        err(&mut s, "ALTER TABLE nosuch ALTER COLUMN b SET STORAGE MAIN"),
        "42P01 relation \"nosuch\" does not exist"
    );
    ok(&mut s, "CREATE VIEW v1 AS SELECT a, b FROM s1");
    assert_eq!(
        err(&mut s, "ALTER TABLE v1 ALTER COLUMN b SET STORAGE MAIN"),
        "42809 ALTER action ALTER COLUMN ... SET STORAGE cannot be performed on relation \"v1\""
    );
    ok(&mut s, "CREATE TYPE mood AS ENUM ('a')");
    ok(&mut s, "CREATE DOMAIN dt AS text");
    assert_eq!(
        err(&mut s, "CREATE TABLE s4 (m mood STORAGE MAIN)"),
        "0A000 column data type mood can only have storage PLAIN"
    );
    ok(
        &mut s,
        "CREATE TABLE s4 (m mood STORAGE PLAIN, d dt STORAGE MAIN COMPRESSION lz4, j jsonb STORAGE EXTERNAL)",
    );
    ok(&mut s, "CREATE TABLE l1 (LIKE s1)");
    ok(
        &mut s,
        "CREATE TABLE l2 (LIKE s1 INCLUDING STORAGE INCLUDING COMPRESSION)",
    );
    assert_eq!(one(&mut s, SHOWN), WANT);
    let _ = s;
    child = across_restarts(&dir, child, |s| assert_eq!(one(s, SHOWN), WANT));
    let _ = child.kill();
}
