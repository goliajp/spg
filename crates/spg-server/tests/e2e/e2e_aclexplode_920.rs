//! 9.2.0 — `aclexplode` in FROM, beside the relation whose ACL it reads.
//!
//! SPG refused it (`table function aclexplode() is not supported in
//! FROM`). It is one row per privilege, grantee 0 for PUBLIC, in the order
//! PostgreSQL 18.6 lists the bits.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn aclexplode_lists_each_privilege() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE rg",
        "CREATE TABLE ta (a int)",
        "GRANT SELECT, INSERT ON ta TO rg WITH GRANT OPTION",
        "GRANT UPDATE ON ta TO PUBLIC",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT coalesce(g.rolname, '-'), e.privilege_type, e.is_grantable \
             FROM pg_class c, aclexplode(c.relacl) e LEFT JOIN pg_roles g ON g.oid = e.grantee \
             WHERE c.relname = 'ta' AND e.grantee <> c.relowner ORDER BY 1, 2"
        ),
        ["-|UPDATE|f", "rg|INSERT|t", "rg|SELECT|t"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT count(*) FROM pg_class c, aclexplode(c.relacl) e \
             WHERE c.relname = 'ta' AND e.grantee = c.relowner"
        ),
        ["8"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT e.privilege_type FROM pg_class c, aclexplode(c.relacl) e \
             WHERE c.relname = 'ta' AND e.grantee = 0"
        ),
        ["UPDATE"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
