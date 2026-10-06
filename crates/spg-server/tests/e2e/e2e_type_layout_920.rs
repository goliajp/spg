//! 9.2.0 — `pg_attribute` and `pg_type` give each column and type the
//! alignment, storage and pass-by-value PostgreSQL gives it: a variable
//! length type aligns to an int, numeric is stored `m`, uuid and name
//! align to a byte, an enum is a 4-byte value in a view too, and a domain
//! is laid out as its base type. SPG derived all three from the length,
//! so every variable-length column read `d` and numeric read `x`.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_column_is_laid_out_as_its_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE le AS ENUM ('a')",
        "CREATE TYPE lc AS (x int, y text, z numeric)",
        "CREATE DOMAIN ld AS numeric",
        "CREATE DOMAIN lu AS uuid",
        "CREATE TABLE lt (a le, b lc, c ld, d lu, e le[], f int[], g numeric, h uuid, \
         i name, j bytea, k text, l lc[])",
        "CREATE VIEW lv AS SELECT a, c, d, 1.5::numeric AS n FROM lt",
        "ALTER TABLE lt DROP COLUMN g",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(c.relname || '.' || attname || ':' || attlen || attbyval::text \
             || attalign::text || attstorage::text, ' ' ORDER BY c.relname, attnum) \
             FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid \
             WHERE c.relname IN ('lt', 'lv', 'lc', 'pg_class') AND attnum BETWEEN 1 AND 3 \
             OR c.relname IN ('lt', 'lv', 'lc') AND attnum > 3"
        ),
        "lc.x:4trueip lc.y:-1falseix lc.z:-1falseim lt.a:4trueip lt.b:-1falsedx \
         lt.c:-1falseim lt.d:16falsecp lt.e:-1falseix lt.f:-1falseix \
         lt.........pg.dropped.7........:-1falseim lt.h:16falsecp lt.i:64falsecp \
         lt.j:-1falseix lt.k:-1falseix lt.l:-1falsedx lv.a:4trueip lv.c:-1falseim lv.d:16falsecp \
         lv.n:-1falseim pg_class.oid:4trueip pg_class.relname:64falsecp \
         pg_class.relnamespace:4trueip"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(typname || ':' || typlen || typbyval::text || typalign::text \
             || typstorage::text, ' ' ORDER BY typname) FROM pg_type \
             WHERE typname IN ('ld', 'lu', '_ld', '_lu', '_lc')"
        ),
        "_lc:-1falsedx _ld:-1falseix _lu:-1falseix ld:-1falseim lu:16falsecp"
    );
    let _ = child.kill();
}
