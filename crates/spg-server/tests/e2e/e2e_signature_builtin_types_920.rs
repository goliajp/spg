//! 9.2.0 — every built-in type names a function's argument or result.
//! Since CREATE FUNCTION began refusing a type that does not exist, a
//! signature with `regclass`, `regtype`, `tid`, `oidvector`, `refcursor`,
//! `jsonpath` and the other built-in types outside SPG's column types was
//! refused as naming no type, which PostgreSQL 18.6 and 9.1.0 accept.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_signature_takes_every_builtin_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (i, ty) in [
        "regclass",
        "regproc",
        "regprocedure",
        "regtype",
        "regoper",
        "regnamespace",
        "regrole",
        "regconfig",
        "cid",
        "tid",
        "int2vector",
        "oidvector",
        "aclitem",
        "refcursor",
        "jsonpath",
        "pg_snapshot",
        "txid_snapshot",
    ]
    .into_iter()
    .enumerate()
    {
        ok(
            &mut s,
            &format!("CREATE FUNCTION r{i}() RETURNS {ty} LANGUAGE sql AS 'SELECT NULL::{ty}'"),
        );
        ok(
            &mut s,
            &format!("CREATE FUNCTION a{i}(x {ty}) RETURNS int LANGUAGE sql AS 'SELECT 1'"),
        );
    }
    assert_eq!(rows(&mut s, "SELECT r0() IS NULL, a0('pg_class')"), "t|1\n");
    child.kill().unwrap();
    child.wait().unwrap();
}
