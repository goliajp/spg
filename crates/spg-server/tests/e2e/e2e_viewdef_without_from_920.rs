//! 9.2.0 — a view whose body has no FROM is laid out as PostgreSQL 18.6
//! lays it out: one output column a line, four spaces in, and a WHERE on
//! a line of its own. SPG wrote the stored body on one line.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_view_without_from_is_laid_out() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE VIEW v1 AS SELECT 1 AS a, 2 AS b",
        "CREATE VIEW v2 AS SELECT 1 AS a",
        "CREATE VIEW v3 AS SELECT 1 + 2 AS a, now() AS c",
        "CREATE VIEW v5 AS SELECT 1 AS a, 2 AS b WHERE true",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT pg_get_viewdef('v1'::regclass)",
            " SELECT 1 AS a,\n    2 AS b;",
        ),
        (
            "SELECT pg_get_viewdef('v1'::regclass, true)",
            " SELECT 1 AS a,\n    2 AS b;",
        ),
        ("SELECT pg_get_viewdef('v2'::regclass)", " SELECT 1 AS a;"),
        (
            "SELECT pg_get_viewdef('v3'::regclass)",
            " SELECT (1 + 2) AS a,\n    now() AS c;",
        ),
        (
            "SELECT pg_get_viewdef('v5'::regclass)",
            " SELECT 1 AS a,\n    2 AS b\n  WHERE true;",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
