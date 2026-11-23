//! 9.2.0 — `pg_export_snapshot()` answered NULL and `SET TRANSACTION
//! SNAPSHOT` was a syntax error, so `pg_dump --jobs` failed as its first
//! worker started. A snapshot one transaction exports is now the one
//! another REPEATABLE READ transaction reads, until the exporter ends, and
//! the refusals are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_imported_snapshot_reads_what_the_exporter_saw() {
    let dir = unique_dir();
    let (mut child, mut b) = start(&dir);
    let (mut a, mut c) = (reconnect(&dir), reconnect(&dir));
    ok(&mut b, "CREATE TABLE snapt (id int)");
    ok(&mut b, "INSERT INTO snapt VALUES (1)");
    ok(&mut a, "BEGIN ISOLATION LEVEL REPEATABLE READ");
    let id = one(&mut a, "SELECT pg_export_snapshot()");
    ok(&mut b, "INSERT INTO snapt VALUES (2)");
    ok(&mut c, "BEGIN ISOLATION LEVEL REPEATABLE READ");
    ok(&mut c, &format!("SET TRANSACTION SNAPSHOT '{id}'"));
    // the exporter's view, and the importer's own writes in it
    assert_eq!(one(&mut c, "SELECT count(*) FROM snapt"), "1");
    ok(&mut c, "INSERT INTO snapt VALUES (3)");
    assert_eq!(one(&mut c, "SELECT count(*) FROM snapt"), "2");
    ok(&mut c, "ROLLBACK");
    // the refusals, in PostgreSQL's order
    ok(&mut c, "BEGIN");
    let e = err(&mut c, &format!("SET TRANSACTION SNAPSHOT '{id}'"));
    assert!(
        e.contains("must have isolation level SERIALIZABLE or REPEATABLE READ"),
        "{e}"
    );
    ok(&mut c, "ROLLBACK");
    ok(&mut c, "BEGIN ISOLATION LEVEL REPEATABLE READ");
    ok(&mut c, "SELECT 1");
    let e = err(&mut c, &format!("SET TRANSACTION SNAPSHOT '{id}'"));
    assert!(e.contains("must be called before any query"), "{e}");
    ok(&mut c, "ROLLBACK");
    ok(&mut c, "BEGIN ISOLATION LEVEL REPEATABLE READ");
    let e = err(&mut c, "SET TRANSACTION SNAPSHOT 'nonsense'");
    assert!(
        e.contains("invalid snapshot identifier: \"nonsense\""),
        "{e}"
    );
    ok(&mut c, "ROLLBACK");
    // gone once its exporter ends
    ok(&mut a, "COMMIT");
    ok(&mut c, "BEGIN ISOLATION LEVEL REPEATABLE READ");
    let e = err(&mut c, &format!("SET TRANSACTION SNAPSHOT '{id}'"));
    assert!(
        e.contains(&format!("snapshot \"{id}\" does not exist")),
        "{e}"
    );
    ok(&mut c, "ROLLBACK");
    child.kill().unwrap();
    child.wait().unwrap();
}
