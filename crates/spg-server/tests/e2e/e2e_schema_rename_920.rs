//! 9.2.0 — a renamed schema keeps its oid.
//!
//! `ALTER SCHEMA s RENAME TO s2` dropped the schema and made a new one, so
//! its oid changed: a stored `regnamespace` read as a number and a join on
//! `pg_namespace.oid` lost it. Expected values are PostgreSQL 18.6's for
//! the same statements; each is read live, after a kill, and after a
//! checkpoint and a kill.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_renamed_schema_keeps_its_oid_owner_and_grants() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE ra",
        "CREATE ROLE rc",
        "CREATE SCHEMA s71 AUTHORIZATION ra",
        "GRANT USAGE ON SCHEMA s71 TO rc",
        "CREATE TABLE tn (n regnamespace)",
        "INSERT INTO tn VALUES ('s71')",
    ] {
        ok(&mut s, sql);
    }
    let before = one(&mut s, "SELECT 's71'::regnamespace::oid");
    ok(&mut s, "ALTER SCHEMA s71 RENAME TO s71r");
    let mut child = across_restarts(&dir, child, |s| {
        let sql = format!(
            "SELECT 's71r'::regnamespace::oid = {before}, n, nspowner::regrole, \
             has_schema_privilege('rc', 's71r', 'USAGE') \
             FROM tn, pg_namespace WHERE nspname = 's71r'"
        );
        assert_eq!(one(s, &sql), "t|s71r|ra|t", "{sql}");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
