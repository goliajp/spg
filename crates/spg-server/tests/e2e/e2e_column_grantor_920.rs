//! 9.2.0 — a column privilege granted by a superuser or by a member of the
//! owning role is recorded as granted by the table's owner, as on
//! PostgreSQL. It was recorded as granted by whoever ran the GRANT.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_column_grant_is_the_owners() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE cso",
        "CREATE ROLE csm",
        "CREATE ROLE csg",
        "GRANT cso TO csm",
        "CREATE TABLE cs_t (a int, b int)",
        "ALTER TABLE cs_t OWNER TO cso",
        "GRANT SELECT (a) ON cs_t TO csg",
        "SET ROLE csm",
        "GRANT UPDATE (b) ON cs_t TO csg",
        "RESET ROLE",
    ] {
        ok(&mut s, sql);
    }
    let acls = "SELECT string_agg(attname || ':' || coalesce(attacl::text, '-'), ' ' \
                ORDER BY attname) FROM pg_attribute \
                WHERE attrelid = 'cs_t'::regclass AND attnum > 0";
    assert_eq!(one(&mut s, acls), "a:{csg=r/cso} b:{csg=w/cso}");
    ok(&mut s, "REVOKE SELECT (a) ON cs_t FROM csg");
    assert_eq!(one(&mut s, acls), "a:- b:{csg=w/cso}");
    let _ = child.kill();
}
