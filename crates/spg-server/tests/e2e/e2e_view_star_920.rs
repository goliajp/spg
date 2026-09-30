//! 9.2.0 — a view's `*` over another view is fixed into its definition.
//!
//! PostgreSQL expands `*` when the view is created, whatever it ranges
//! over; SPG did so for a table but kept `SELECT * FROM v` for a view, so
//! the outer view grew a column whenever the inner one did. Expected
//! values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_star_over_a_view_is_expanded_when_the_view_is_made() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (id int, x int)",
        "CREATE VIEW v AS SELECT id, x FROM t",
        "CREATE VIEW vv AS SELECT * FROM v",
        "CREATE VIEW vr (a, b) AS SELECT id, x FROM t",
        "CREATE VIEW vvr AS SELECT v2.* FROM vr v2",
        "CREATE OR REPLACE VIEW v AS SELECT id, x, 1 AS y FROM t",
        "CREATE VIEW vt AS SELECT t2.* FROM t t2",
        "CREATE SCHEMA s2",
        "CREATE TABLE s2.t3 (a int)",
        "CREATE TABLE public.t3 (b int)",
        "SET search_path TO s2, public",
        "CREATE VIEW public.vq AS SELECT * FROM public.t3",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT pg_get_viewdef('vv')",
            " SELECT id,\n    x\n   FROM v;",
        ),
        (
            "SELECT pg_get_viewdef('vvr')",
            " SELECT a,\n    b\n   FROM vr v2;",
        ),
        (
            "SELECT count(*) FROM information_schema.columns WHERE table_name = 'vv'",
            "2",
        ),
        (
            "SELECT pg_get_viewdef('public.vt')",
            " SELECT id,\n    x\n   FROM t t2;",
        ),
        (
            "SELECT pg_get_viewdef('public.vq')",
            " SELECT b\n   FROM public.t3;",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
