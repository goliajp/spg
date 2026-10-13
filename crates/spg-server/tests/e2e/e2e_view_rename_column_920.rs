//! 9.2.0 — a view's or a materialized view's column is renamed by `ALTER
//! {TABLE|VIEW|MATERIALIZED VIEW} … RENAME COLUMN`, and `pg_get_viewdef`
//! writes a view's own column names as aliases (`SELECT a AS aa`), as
//! PostgreSQL 18.6 does. SPG refused the rename (`relation "v" does not
//! exist`, or a syntax error) and wrote `CREATE VIEW w (x, y)`'s body
//! without its names.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::{across_restarts, err, start};
use crate::e2e_table_locks_920::unique_dir;

const DEFS: &str = "SELECT pg_get_viewdef('v'::regclass) || pg_get_viewdef('w'::regclass) || pg_get_viewdef('m'::regclass)";

const WANT: &str = " SELECT a AS aa,\n    b AS bb\n   FROM t; SELECT a AS x2,\n    b AS y\n   FROM t; SELECT a AS a2\n   FROM t;\n";

#[test]
fn a_view_column_is_renamed() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b int)",
        "INSERT INTO t VALUES (1, 2)",
        "CREATE VIEW v AS SELECT a, b FROM t",
        "ALTER TABLE v RENAME COLUMN a TO aa",
        "ALTER VIEW v RENAME COLUMN b TO bb",
        "CREATE VIEW w (x, y) AS SELECT a, b FROM t",
        "ALTER VIEW w RENAME COLUMN x TO x2",
        "CREATE MATERIALIZED VIEW m AS SELECT a FROM t",
        "ALTER MATERIALIZED VIEW m RENAME COLUMN a TO a2",
        "INSERT INTO t VALUES (3, 4)",
        "REFRESH MATERIALIZED VIEW m",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        rows(&mut s, "SELECT aa, bb FROM v ORDER BY 1"),
        "1|2\n3|4\n"
    );
    assert_eq!(rows(&mut s, "SELECT a2 FROM m ORDER BY 1"), "1\n3\n");
    assert!(
        err(&mut s, "ALTER VIEW v RENAME COLUMN zz TO y").contains("column \"zz\" does not exist")
    );
    assert!(err(&mut s, "ALTER VIEW v RENAME COLUMN aa TO bb").contains("already exists"));
    assert_eq!(rows(&mut s, DEFS), WANT);
    drop(s);
    let mut child = across_restarts(&dir, child, |s| assert_eq!(rows(s, DEFS), WANT));
    let _ = child.kill();
    let _ = child.wait();
}
