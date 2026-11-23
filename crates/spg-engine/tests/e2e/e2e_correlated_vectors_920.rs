//! 9.2.0 — an outer `oidvector` or `int2vector` column read by a
//! correlated subquery went in as an `oid[]`, which subscripts from 1:
//! `proargtypes[0]` answered NULL, and a subquery comparing with it found
//! no row. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_correlated_catalog_vector_keeps_its_subscripts() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE cv (x int, y text)",
        "CREATE INDEX cv_yx ON cv (y, x)",
        "CREATE FUNCTION cvf(r cv) RETURNS int LANGUAGE sql AS 'SELECT 1'",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        (
            "SELECT (SELECT typname FROM pg_type WHERE oid = proargtypes[0]), \
             (SELECT typname FROM pg_type t WHERE t.oid = p.proargtypes[1]) \
             FROM pg_proc p WHERE p.oid = 'int4pl'::regproc",
            "int4|int4",
        ),
        (
            "SELECT (SELECT proargtypes[0]), (SELECT proargtypes), \
             (SELECT pg_typeof(proargtypes)) FROM pg_proc WHERE oid = 'int4pl'::regproc",
            "23|23 23|oidvector",
        ),
        (
            "SELECT (SELECT relname FROM pg_class WHERE reltype = proargtypes[0]) \
             FROM pg_proc WHERE proname = 'cvf'",
            "cv",
        ),
        (
            "SELECT (SELECT attname FROM pg_attribute WHERE attrelid = 'cv'::regclass \
             AND attnum = indkey[0]) FROM pg_index WHERE indexrelid = 'cv_yx'::regclass",
            "y",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
