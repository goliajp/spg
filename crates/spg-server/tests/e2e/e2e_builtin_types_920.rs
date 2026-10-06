//! 9.2.0 — `pg_type` lists every built-in type PostgreSQL 18.6 has, each
//! with PostgreSQL's own row: its alignment, storage, subscript and
//! analyze functions (SPG derived alignment from the length and put `d` on
//! every variable-length type), the row type of each system catalog, and
//! 69 types that were missing. Every function a type names is a
//! `pg_proc` row, and `format_type` names each type. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_built_in_type_is_postgresqls_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(typname || ':' || typalign::text || typstorage::text || ':' || typsubscript::text \
             || ':' || typanalyze::text || ':' || typinput::text || ':' || typdelim::text, ' ' ORDER BY typname) \
             FROM pg_type WHERE typname IN ('text', 'bytea', '_int4', 'name', 'int2vector', \
             'pg_class', 'lseg', 'box')"
        ),
        "_int4:ix:array_subscript_handler:array_typanalyze:array_in:, \
         box:dp:raw_array_subscript_handler:-:box_in:; \
         bytea:ix:-:-:byteain:, \
         int2vector:ip:array_subscript_handler:-:int2vectorin:, \
         lseg:dp:raw_array_subscript_handler:-:lseg_in:, \
         name:cp:raw_array_subscript_handler:-:namein:, \
         pg_class:dx:-:-:record_in:, \
         text:ix:-:-:textin:,"
    );
    for (sql, want) in [
        (
            "SELECT count(*) FROM pg_type WHERE oid < 16384 AND typnamespace = 11",
            "473",
        ),
        (
            "SELECT format_type('_lseg'::regtype, NULL), format_type(1006, NULL), \
             format_type(2287, NULL)",
            "lseg[]|int2vector[]|record[]",
        ),
        (
            "SELECT 'lseg[]'::regtype::oid, '_lseg'::regtype::oid, 'pg_class'::regtype::oid, \
             '_pg_class'::regtype::text",
            "1018|1018|83|pg_class[]",
        ),
        (
            "SELECT proname, proargtypes::text, prorettype::regtype FROM pg_proc \
             WHERE proname = 'lseg_in'",
            "lseg_in|2275|lseg",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    // every function a built-in type names is in pg_proc
    for col in [
        "typinput",
        "typoutput",
        "typreceive",
        "typsend",
        "typmodin",
        "typmodout",
        "typanalyze",
        "typsubscript",
    ] {
        assert_eq!(
            one(
                &mut s,
                &format!(
                    "SELECT count(*) FROM pg_type t WHERE t.{col} <> 0 \
                     AND NOT EXISTS (SELECT 1 FROM pg_proc p WHERE p.oid = t.{col})"
                )
            ),
            "0",
            "{col}"
        );
    }
    let _ = child.kill();
}
