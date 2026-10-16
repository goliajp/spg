//! 9.2.0 — the types an extension brings have their `pg_type` rows, as
//! pgvector 0.8 and hstore 1.8 give them on PostgreSQL 18.
//!
//! A vector or hstore column's type was oid 0: `format_type` answered
//! `???`, which pg_dump wrote into the table it dumped, `'vector'::regtype`
//! did not exist, and a default was cast to `USER-DEFINED`. Expected values
//! are those of the pgvector/pgvector:pg18 image for the same statements.

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_extension_s_types_are_catalogued_while_it_is_installed() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE EXTENSION vector",
        "CREATE EXTENSION hstore",
        "CREATE TABLE v (e vector(3) DEFAULT '[1,2,3]', h hstore DEFAULT 'a=>1', i int)",
    ] {
        ok(&mut s, sql);
    }
    let oid = ok(&mut s, "SELECT 'vector'::regtype::oid").remove(0);
    let child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT typname, typnamespace::regnamespace, typowner::regrole::text = current_user, typlen, \
                 typbyval, typtype, typcategory, typispreferred, typdelim, typrelid, \
                 typsubscript, typelem::regtype, typarray::regtype, typinput, typoutput, \
                 typreceive, typsend, typmodin, typalign, typstorage, typbasetype, \
                 typtypmod, typndims, typcollation FROM pg_type \
                 WHERE typname IN ('vector','_vector','hstore','_hstore') ORDER BY typname",
                &[
                    "_hstore|public|t|-1|f|b|A|f|,|0|array_subscript_handler|hstore|-|\
                     array_in|array_out|array_recv|array_send|-|i|x|0|-1|0|0",
                    "_vector|public|t|-1|f|b|A|f|,|0|array_subscript_handler|vector|-|\
                     array_in|array_out|array_recv|array_send|vector_typmod_in|i|x|0|-1|0|0",
                    "hstore|public|t|-1|f|b|U|f|,|0|hstore_subscript_handler|-|\
                     hstore[]|hstore_in|hstore_out|hstore_recv|hstore_send|-|i|x|0|-1|0|0",
                    "vector|public|t|-1|f|b|U|f|,|0|-|-|vector[]|vector_in|\
                     vector_out|vector_recv|vector_send|vector_typmod_in|i|e|0|-1|0|0",
                ][..],
            ),
            (
                "SELECT t.typname, d.deptype FROM pg_type t JOIN pg_depend d \
                 ON d.objid = t.oid AND d.classid = 'pg_type'::regclass \
                 JOIN pg_extension e ON e.oid = d.refobjid \
                 AND d.refclassid = 'pg_extension'::regclass \
                 WHERE t.typname IN ('vector','hstore') ORDER BY 1",
                &["hstore|e", "vector|e"],
            ),
            (
                "SELECT attname, format_type(atttypid, atttypmod), atttypmod, \
                 atttypid::regtype FROM pg_attribute \
                 WHERE attrelid = 'v'::regclass AND attnum > 0 ORDER BY attnum",
                &[
                    "e|vector(3)|3|vector",
                    "h|hstore|-1|hstore",
                    "i|integer|-1|integer",
                ],
            ),
            (
                "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef \
                 WHERE adrelid = 'v'::regclass ORDER BY adnum",
                &["'[1,2,3]'::vector", "'\"a\"=>\"1\"'::hstore"],
            ),
            (
                "SELECT 'vector'::regtype, 'hstore'::regtype, 'vector(3)'::regtype, \
                 '_vector'::regtype, 'public.vector'::regtype",
                &["vector|hstore|vector|vector[]|vector"],
            ),
            (
                "SELECT format_type('vector'::regtype, 5), format_type('vector'::regtype, NULL), \
                 format_type('_vector'::regtype, 5), format_type('_hstore'::regtype, NULL)",
                &["vector(5)|vector|vector(5)[]|hstore[]"],
            ),
            (
                "SELECT attname, attstorage FROM pg_attribute \
                 WHERE attrelid = 'v'::regclass AND attnum > 0 ORDER BY attnum",
                &["e|e", "h|x", "i|p"],
            ),
            (
                "SELECT data_type, udt_name FROM information_schema.columns \
                 WHERE table_name = 'v' ORDER BY ordinal_position",
                &["USER-DEFINED|vector", "USER-DEFINED|hstore", "integer|int4"],
            ),
        ] {
            assert_eq!(ok(s, sql), want, "{sql}");
        }
        assert_eq!(ok(s, "SELECT 'vector'::regtype::oid"), [oid.as_str()]);
    });
    // as pg_dump reads them, with an empty search path
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "SET search_path = ''");
    assert_eq!(
        ok(
            &mut s,
            "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
             WHERE attrelid = 'public.v'::regclass AND attnum = 1"
        ),
        ["public.vector(3)"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef \
             WHERE adrelid = 'public.v'::regclass ORDER BY adnum LIMIT 1"
        ),
        ["'[1,2,3]'::public.vector"]
    );
    ok(&mut s, "SET search_path = public");
    for sql in ["DROP TABLE v", "DROP EXTENSION vector"] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT count(*) FROM pg_type WHERE typname IN ('vector', '_vector')"
        ),
        ["0"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT count(*) FROM pg_type WHERE typname IN ('hstore', '_hstore')"
        ),
        ["2"]
    );
    // created again, it is numbered again
    ok(&mut s, "CREATE EXTENSION vector");
    assert_ne!(ok(&mut s, "SELECT 'vector'::regtype::oid"), [oid.as_str()]);
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
}
