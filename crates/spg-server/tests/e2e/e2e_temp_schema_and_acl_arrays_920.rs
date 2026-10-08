//! 9.2.0 — `pg_my_temp_schema()`, and the `aclitem[]` columns of the
//! system catalogs as arrays.
//!
//! `pg_my_temp_schema()` did not exist. `relacl`, `nspacl` and the other
//! privilege columns held one string, so `array_to_string(relacl, ',')`,
//! `array_length(relacl, 1)` and `relacl[2]` were refused as functions or
//! subscripts over a non-array. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn temp_schema_and_acl_arrays() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        ("SELECT pg_my_temp_schema()", "0"),
        ("CREATE TEMP TABLE tmp1 (a int)", ""),
        (
            "SELECT pg_my_temp_schema() <> 0, pg_my_temp_schema() = \
             (SELECT relnamespace FROM pg_class WHERE relname = 'tmp1')",
            "t,t",
        ),
        (
            "SELECT nspname LIKE 'pg_temp_%' FROM pg_namespace WHERE oid = pg_my_temp_schema()",
            "t",
        ),
        ("SELECT pg_is_other_temp_schema(pg_my_temp_schema())", "f"),
        ("CREATE TABLE ac (a int)", ""),
        ("GRANT SELECT ON ac TO PUBLIC", ""),
        (
            "SELECT '{' || array_to_string(relacl, ',') || '}' = relacl::text, \
             array_length(relacl, 1), relacl[2]::text LIKE '=r/%', cardinality(relacl) \
             FROM pg_class WHERE relname = 'ac'",
            "t,2,t,2",
        ),
        (
            "SELECT array_to_string(nspacl, ',') LIKE '%=U%' FROM pg_namespace \
             WHERE nspname = 'public'",
            "t",
        ),
    ] {
        if want.is_empty() {
            ok(&mut s, sql);
        } else {
            assert_eq!(one(&mut s, sql).replace('|', ","), want, "{sql}");
        }
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
