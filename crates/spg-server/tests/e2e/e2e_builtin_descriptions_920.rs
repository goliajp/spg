//! 9.2.0 — a built-in object's own description. PostgreSQL 18.6 gives its
//! functions, types, operators, access methods, languages, schemas and
//! collations one in `pg_description`, which `obj_description` reads; SPG
//! had none. A COMMENT replaces it, and `COMMENT … IS NULL` or `IS ''`
//! removes it, as PostgreSQL removes the row. `'pg_catalog.+(int4,int4)'`
//! is an operator signature too. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

const LOWER: &str = "SELECT obj_description('lower(text)'::regprocedure, 'pg_proc')";

#[test]
fn a_builtin_object_has_its_description() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT obj_description('lower(text)'::regprocedure, 'pg_proc'), \
             obj_description('int4'::regtype, 'pg_type'), \
             obj_description('pg_catalog.+(int4,int4)'::regoperator, 'pg_operator')",
            "lowercase|-2 billion to 2 billion integer, 4-byte storage|add\n",
        ),
        (
            "SELECT obj_description(403, 'pg_am'), obj_description(12, 'pg_language'), \
             obj_description(99, 'pg_namespace'), obj_description(100, 'pg_collation')",
            "b-tree index access method|built-in functions|reserved schema for TOAST tables|\
             database's default collation\n",
        ),
        (
            "SELECT string_agg(d.description, ', ' ORDER BY d.description) FROM pg_description d \
             JOIN pg_proc p ON p.oid = d.objoid AND d.classoid = 'pg_proc'::regclass \
             WHERE p.proname = 'upper'",
            "upper bound of multirange, upper bound of range, uppercase\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "COMMENT ON FUNCTION lower(text) IS 'mine'");
    assert_eq!(rows(&mut s, LOWER), "mine\n");
    ok(&mut s, "COMMENT ON FUNCTION lower(text) IS NULL");
    assert_eq!(rows(&mut s, LOWER), "\n");
    ok(&mut s, "COMMENT ON FUNCTION upper(text) IS ''");
    assert_eq!(
        rows(
            &mut s,
            "SELECT obj_description('upper(text)'::regprocedure, 'pg_proc') IS NULL"
        ),
        "t\n"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
