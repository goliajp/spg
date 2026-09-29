//! 9.2.0 — a database that only ever had its log keeps its OIDs.
//!
//! Recovery tells a log this release started from one an older release
//! wrote by the record the new one begins with; the older kind is
//! numbered by that release's rule (the upgrade fixtures pin that). This
//! pins the other half: a new database, never checkpointed, comes back
//! from a crash with the numbers it had.

use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};

#[test]
fn a_new_database_keeps_its_numbers_through_a_crash() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE TYPE mood AS ENUM ('a')",
        "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
    ] {
        ok(&mut s, sql);
    }
    let q = "SELECT 't'::regclass::oid || ',' || 'mood'::regtype::oid || ',' || \
             (SELECT oid FROM pg_proc WHERE proname = 'f')";
    let before = ok(&mut s, q).join(",");
    assert!(before.starts_with("100000"), "{before}");
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(ok(&mut s, q).join(","), before);
    child.kill().unwrap();
}
