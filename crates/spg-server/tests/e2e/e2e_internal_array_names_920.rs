//! 9.2.0 — a built-in array type by its catalog name: `_int4` is
//! `int4[]` in a column, a cast and a function's signature, schema
//! qualified or not. SPG refused `_int4` as a type that does not exist,
//! and a function declared `fa(x _int4) RETURNS _text` answered NULL where
//! PostgreSQL 18.6 answers `{5}`. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn an_array_type_is_named_by_its_catalog_name() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE ta (a _int4, b _text, c pg_catalog._int8, d _varchar, e _numeric, f _bool)",
        "INSERT INTO ta VALUES (ARRAY[1], ARRAY['x'], ARRAY[2], ARRAY['v'], ARRAY[1.5], ARRAY[true])",
        "CREATE FUNCTION fa(x _int4) RETURNS _text LANGUAGE sql AS $q$ SELECT ARRAY[x[1]::text] $q$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT a, b, c, d, e, f FROM ta",
            "{1}|{x}|{2}|{v}|{1.5}|{t}\n",
        ),
        (
            "SELECT pg_typeof(a), pg_typeof(b), pg_typeof(c), pg_typeof(d), pg_typeof(e), \
             pg_typeof(f) FROM ta",
            "integer[]|text[]|bigint[]|character varying[]|numeric[]|boolean[]\n",
        ),
        (
            "SELECT ' {1,2} '::_int4, '{x}'::pg_catalog._text, pg_typeof('{1}'::_float8), \
             CAST('{t}' AS _bool)",
            "{1,2}|{x}|double precision[]|{t}\n",
        ),
        (
            "SELECT fa(ARRAY[5]), pg_typeof(fa(ARRAY[5]))",
            "{5}|text[]\n",
        ),
        (
            "SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum) \
             FROM pg_attribute WHERE attrelid = 'ta'::regclass AND attnum > 0",
            "integer[],text[],bigint[],character varying[],numeric[],boolean[]\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
