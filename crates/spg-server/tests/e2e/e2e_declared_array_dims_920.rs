//! 9.2.0 — `pg_attribute.attndims` is the number of `[]`s a column's or a
//! composite field's type was declared with, as on PostgreSQL 18.6:
//! `int[][]` 2, `int[3][3][3]` 3, `text[]` 1, and 0 for an array column
//! made without a declaration (CREATE TABLE AS, LIKE, INHERITS, a partition,
//! a view) or named by its internal name (`_int4`). Every array column read
//! 1 once a further `[]` stopped making a type of its own, and a composite
//! field the same. The declared count survives a restart, with and without
//! a checkpoint; the type is the plain array type either way.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const DIMS: &str = "SELECT string_agg(c.relname || '.' || attname || '=' || attndims || ':' \
                    || format_type(atttypid, atttypmod), ' ' ORDER BY c.relname, attnum) \
                    FROM pg_attribute a JOIN pg_class c ON c.oid = attrelid \
                    WHERE c.relname IN ('d2', 'd3', 'd4', 'd6', 'v2', 'd7', 'pp', 'pp1', 'ct2') \
                    AND attnum > 0 AND NOT attisdropped";

// PostgreSQL 18.6's answer to the statements below
const WANT: &str = "ct2.f=2:integer[] ct2.h=3:integer[] ct2.m=3:bigint[] ct2.k=2:integer[] \
    d2.a=2:integer[] d2.b=2:text[] d2.c=1:text[] d2.d=3:integer[] d2.e=0:integer \
    d2.h=0:integer[] d2.i=2:character varying(5)[] d2.j=3:integer[] d2.k=1:bigint[] \
    d3.a=0:integer[] d3.b=0:text[] d3.c=0:text[] d3.d=0:integer[] d3.e=0:integer \
    d3.h=0:integer[] d3.i=0:character varying(5)[] d3.j=0:integer[] d3.k=0:bigint[] \
    d4.a=0:integer[] d4.b=0:text[] d4.c=0:text[] d4.d=0:integer[] d4.e=0:integer \
    d4.h=0:integer[] d4.i=0:character varying(5)[] d4.j=0:integer[] d4.k=0:bigint[] \
    d6.a=0:integer[] d6.b=0:text[] d6.c=0:text[] d6.d=0:integer[] d6.e=0:integer \
    d6.h=0:integer[] d6.i=0:character varying(5)[] d6.j=0:integer[] d6.k=0:bigint[] \
    d6.x=0:integer d7.a=3:integer[] d7.b=0:integer pp.a=2:integer[] pp.k=0:integer \
    pp1.a=0:integer[] pp1.k=0:integer \
    v2.a=0:integer[] v2.b=0:text[] v2.c=0:text[] v2.d=0:integer[] v2.e=0:integer \
    v2.h=0:integer[] v2.j=0:integer[] v2.k=0:bigint[]";

#[test]
fn attndims_counts_the_declared_dimensions() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE d2 (a int[][], b text[][], c text[], d int[3][3][3], e int, h _int4, \
         i varchar(5)[][])",
        "ALTER TABLE d2 ADD COLUMN j int[][][]",
        "ALTER TABLE d2 ADD COLUMN k bigint[]",
        "CREATE TABLE d3 AS SELECT * FROM d2",
        "CREATE TABLE d4 (LIKE d2)",
        "CREATE TABLE d6 (x int) INHERITS (d2)",
        "CREATE VIEW v2 AS SELECT a, b, c, d, e, h, j, k FROM d2",
        "CREATE TABLE d7 (a int[], b int)",
        "ALTER TABLE d7 ALTER COLUMN a TYPE int[][][]",
        "CREATE TABLE pp (a int[][], k int) PARTITION BY LIST (k)",
        "CREATE TABLE pp1 PARTITION OF pp FOR VALUES IN (1)",
        "CREATE TYPE ct2 AS (f int[][], g text[], h int[2][2][2], m int)",
        "ALTER TYPE ct2 ADD ATTRIBUTE k int[][]",
        "ALTER TYPE ct2 ALTER ATTRIBUTE m TYPE bigint[][][]",
        "ALTER TYPE ct2 DROP ATTRIBUTE g",
    ] {
        ok(&mut s, sql);
    }
    let want = WANT.split_whitespace().collect::<Vec<_>>().join(" ");
    let squeeze = |got: String| got.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(squeeze(one(&mut s, DIMS)), want);
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(squeeze(one(s, DIMS)), want);
    });
    let _ = child.kill();
    let _ = child.wait();
}

// a field a CASCADE drops takes its count and its collation with it, as on PostgreSQL 18.6
#[test]
fn a_field_dropped_by_cascade_takes_its_dimensions_and_collation() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE e AS ENUM ('a')",
        "CREATE TYPE c AS (x e, y int[][], z int, w text COLLATE \"C\", v text)",
        "CHECKPOINT",
        "DROP TYPE e CASCADE",
    ] {
        ok(&mut s, sql);
    }
    let fields = "SELECT string_agg(attname || '=' || attndims || ':' || \
                  attcollation::regcollation::text, ' ' ORDER BY attnum) FROM pg_attribute \
                  WHERE attrelid = 'c'::regclass AND attnum > 0 AND NOT attisdropped";
    let want = "y=2:- z=0:- w=0:\"C\" v=0:\"default\"";
    let mut child = across_restarts(&dir, child, |s| assert_eq!(one(s, fields), want));
    let _ = child.kill();
    let _ = child.wait();
}
