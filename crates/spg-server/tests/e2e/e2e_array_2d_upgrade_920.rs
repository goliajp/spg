//! 9.2.0 — the `int[][]`, `bigint[][]`, `text[][]` and `bool[][]` columns
//! 9.1.0 made become plain array columns when the database is opened, as
//! PostgreSQL has one array type for every number of dimensions. 9.1.0
//! stored them with a two-dimensional type of their own, under which a
//! `bigint[][]` column refused `ARRAY[[7,8]]`, a `bool[][]` one refused
//! `'{{t},{f}}'` and `=` against a literal was operator does not exist.
//! The fixture is 9.1.0's own directory, checkpointed: `CREATE TABLE g (id
//! int, i int[][], b bigint[][], t text[][], o bool[][])` and two rows.

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::one;
use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};
use std::path::Path;

#[test]
fn a_matrix_column_an_older_release_made_still_serves() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/array-2d/910-checkpoint");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(concat_ws('|', id, i, b, t, o, i[2][1], array_dims(t), o[1][2]), ';' ORDER BY id) FROM g"
        ),
        "1|{{1,2},{3,NULL}}|{{10,20}}|{{a,b},{c,d}}|{{t,f},{f,t}}|3|[1:2][1:2]|f;2|{}|{{x}}|[1:1][1:1]"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'g'::regclass AND attnum > 1"
        ),
        "integer[],bigint[],text[],boolean[]"
    );
    // each was declared with two `[]`s, which attndims reports, before and after the restart
    let dims = "SELECT string_agg(attndims::text, ',' ORDER BY attnum) FROM pg_attribute \
                WHERE attrelid = 'g'::regclass AND attnum > 0";
    assert_eq!(one(&mut s, dims), "0,2,2,2,2");
    ok(
        &mut s,
        "INSERT INTO g VALUES (3, '{{5}}', ARRAY[[7,8]], '{{y,z}}', '{{t},{f}}')",
    );
    ok(&mut s, "UPDATE g SET i = '{{9,9}}' WHERE id = 2");
    let all = "SELECT string_agg(concat_ws('|', id, i, b, t, o), ';' ORDER BY id) FROM g";
    let want = "1|{{1,2},{3,NULL}}|{{10,20}}|{{a,b},{c,d}}|{{t,f},{f,t}};2|{{9,9}}|{{x}};\
                3|{{5}}|{{7,8}}|{{y,z}}|{{t},{f}}";
    assert_eq!(one(&mut s, all), want);
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM g WHERE i = '{{1,2},{3,NULL}}' OR o = '{{t},{f}}'"
        ),
        "2"
    );
    // the rewritten columns are written out at once, and a restart reads them back
    child.kill().unwrap();
    child.wait().unwrap();
    let image = |d: &Path| std::fs::read(d.join("d.spgdb")).unwrap();
    assert_ne!(image(&dir), image(&fixture));
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(one(&mut s, all), want);
    assert_eq!(
        one(
            &mut s,
            "SELECT pg_typeof(b), (SELECT b FROM g WHERE id = 3) = ARRAY[[7,8]]::bigint[] FROM g WHERE id = 1"
        ),
        "bigint[]|t"
    );
    assert_eq!(one(&mut s, dims), "0,2,2,2,2");
    child.kill().unwrap();
    child.wait().unwrap();
}

// a composite field 9.1.0 stored with the two-dimensional type, which recorded no count: 9.1.0's
// own directory, checkpointed, after `CREATE TYPE c2 AS (f int[][], g text[], b bigint[][],
// t text[][], n int)`; PostgreSQL 18.6 reads 2, 1, 2, 2, 0
#[test]
fn a_matrix_field_an_older_release_made_reads_two_dimensions() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/array-2d/910-composite-checkpoint");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    let dims = "SELECT string_agg(attname || '=' || attndims, ' ' ORDER BY attnum) \
                FROM pg_attribute WHERE attrelid = 'c2'::regclass AND attnum > 0";
    assert_eq!(one(&mut s, dims), "f=2 g=1 b=2 t=2 n=0");
    child.kill().unwrap();
    child.wait().unwrap();
}
