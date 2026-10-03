//! 9.2.0 — a table's owner, and a role holding its privileges, read and
//! write it past its row-level security policies unless the table FORCEs
//! them, as on PostgreSQL.
//!
//! Every non-superuser was held to the policies, the owner included, so
//! the owner of a table whose policy shows each role its own rows could
//! no longer see or update the rest. Expected values are PostgreSQL 18.6's
//! for the same statements.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_owner_is_not_bound_by_its_tables_policies_unless_forced() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE alice",
        "CREATE ROLE bob",
        "CREATE ROLE carol",
        "CREATE ROLE dave",
        "GRANT alice TO carol",
        "GRANT alice TO dave WITH INHERIT FALSE",
        "GRANT ALL ON SCHEMA public TO alice",
        "SET ROLE alice",
        "CREATE TABLE rt (id int, who text)",
        "INSERT INTO rt VALUES (1, 'alice'), (2, 'bob')",
        "ALTER TABLE rt ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY p_who ON rt USING (who = current_user)",
        "GRANT SELECT, UPDATE ON rt TO bob, carol, dave",
    ] {
        ok(&mut s, sql);
    }
    let ids = "SELECT coalesce(string_agg(id::text, ',' ORDER BY id), '') FROM rt";
    assert_eq!(one(&mut s, ids), "1,2");
    ok(&mut s, "UPDATE rt SET id = id + 10");
    assert_eq!(one(&mut s, ids), "11,12");
    for (role, want) in [("bob", "12"), ("carol", "11,12"), ("dave", "")] {
        ok(&mut s, &format!("SET ROLE {role}"));
        assert_eq!(one(&mut s, ids), want, "{role}");
    }
    ok(&mut s, "SET ROLE alice");
    ok(&mut s, "INSERT INTO rt VALUES (3, 'zed')");
    let joined = "SELECT count(*) FROM rt a JOIN rt b USING (id)";
    assert_eq!(one(&mut s, joined), "3");
    ok(&mut s, "ALTER TABLE rt FORCE ROW LEVEL SECURITY");
    assert_eq!(one(&mut s, ids), "11");
    assert_eq!(one(&mut s, joined), "1");
    assert_eq!(
        err(&mut s, "INSERT INTO rt VALUES (4, 'zed')"),
        "42501 new row violates row-level security policy for table \"rt\""
    );
    ok(&mut s, "SET ROLE carol");
    assert_eq!(one(&mut s, ids), "");
    child.kill().unwrap();
    child.wait().unwrap();
}
