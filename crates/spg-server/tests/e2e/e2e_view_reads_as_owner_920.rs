//! 9.2.0 — CREATE VIEW checks no privilege on what the view reads.
//! PostgreSQL 18.6 checks those reads when the view is read, as the
//! view's owner; SPG checked them at CREATE as the creator, so a role
//! could not define a view over a table it was to be granted later. A
//! materialized view and CREATE TABLE AS read at once and are still
//! refused. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::unique_dir;

const DENIED: &str = "permission denied for table vt";

#[test]
fn a_view_is_defined_unchecked_and_read_as_its_owner() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE vu1",
        "CREATE ROLE vu2",
        "GRANT CREATE ON SCHEMA public TO vu1",
        "CREATE TABLE vt (a int, b text)",
        "INSERT INTO vt VALUES (1, 'x')",
        "SET ROLE vu1",
        "CREATE VIEW vv AS SELECT a FROM vt",
        "CREATE VIEW vv2 AS SELECT a, b FROM vt WHERE a > 0",
        "CREATE OR REPLACE VIEW vv2 AS SELECT a, b FROM vt WHERE a > 0",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "CREATE MATERIALIZED VIEW mv AS SELECT a FROM vt",
        "CREATE TABLE ctas AS SELECT a FROM vt",
        "SELECT * FROM vv",
    ] {
        let e = err(&mut s, sql);
        assert!(e.contains("42501") && e.contains(DENIED), "{sql}: {e}");
    }
    let e = err(&mut s, "CREATE VIEW vv3 AS SELECT nosuch FROM vt");
    assert!(e.contains("42703"), "{e}");
    // a superuser reads the view as its owner too
    ok(&mut s, "GRANT SELECT ON vv TO vu2");
    ok(&mut s, "RESET ROLE");
    let e = err(&mut s, "SELECT * FROM vv");
    assert!(e.contains(DENIED), "{e}");
    ok(&mut s, "GRANT SELECT ON vt TO vu1");
    ok(&mut s, "SET ROLE vu2");
    assert_eq!(rows(&mut s, "SELECT * FROM vv"), "1\n");
    let e = err(&mut s, "SELECT * FROM vt");
    assert!(e.contains(DENIED), "{e}");
    for sql in [
        "RESET ROLE",
        "REVOKE SELECT ON vt FROM vu1",
        "GRANT SELECT (a) ON vt TO vu1",
        "SET ROLE vu1",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(rows(&mut s, "SELECT * FROM vv"), "1\n");
    let e = err(&mut s, "SELECT * FROM vv2");
    assert!(e.contains(DENIED), "{e}");
    child.kill().unwrap();
    child.wait().unwrap();
}
