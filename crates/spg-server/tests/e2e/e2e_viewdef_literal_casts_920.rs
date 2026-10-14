//! 9.2.0 — a view's output column cast from a string constant is written
//! `'x'::text`, as PostgreSQL 18.6's deparse writes it, in the plain and
//! the pretty form alike. SPG wrote `('x')::text`: the output columns went
//! through the AST's own spelling, where the WHERE clause already went
//! through the deparse.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_cast_constant_in_a_view_is_written_as_pg_writes_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (x int, y int)",
        "CREATE VIEW v1 AS SELECT 'x'::text AS b, x, x::text AS c, 2::bigint AS d FROM t",
        "CREATE VIEW v3 AS SELECT x FROM t WHERE x::text = 'a'::text",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT pg_get_viewdef('v1'::regclass)",
            " SELECT 'x'::text AS b,\n    x,\n    (x)::text AS c,\n    (2)::bigint AS d\n   FROM t;",
        ),
        (
            "SELECT pg_get_viewdef('v1'::regclass, true)",
            " SELECT 'x'::text AS b,\n    x,\n    x::text AS c,\n    2::bigint AS d\n   FROM t;",
        ),
        (
            "SELECT pg_get_viewdef('v3'::regclass)",
            " SELECT x\n   FROM t\n  WHERE ((x)::text = 'a'::text);",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
