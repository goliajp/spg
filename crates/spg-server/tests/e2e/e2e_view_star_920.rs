//! 9.2.0 — a view's `*` over another view is fixed into its definition.
//!
//! PostgreSQL expands `*` when the view is created, whatever it ranges
//! over; SPG did so for a table but kept `SELECT * FROM v` for a view, so
//! the outer view grew a column whenever the inner one did. Expected
//! values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{err, one, start};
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

/// A view read in a FROM is still the view to everything else in the
/// statement: SPG read it through a working table of the view's name, so
/// `'v'::regclass` there named that table.
#[test]
fn a_view_read_in_a_query_keeps_its_identity() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (id int, x int)",
        "INSERT INTO t VALUES (1, 10), (2, 20)",
        "CREATE VIEW v AS SELECT id, x FROM t",
    ] {
        ok(&mut s, sql);
    }
    let same = "SELECT count(*), bool_and('v'::regclass::oid = \
                (SELECT oid FROM pg_class WHERE relname = 'v')) FROM v";
    assert_eq!(one(&mut s, same), "2|t");
    for (sql, want) in [
        ("SELECT v.id FROM v ORDER BY 1", ["1", "2"]),
        ("SELECT public.v.x FROM public.v ORDER BY 1", ["10", "20"]),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    let join = "SELECT count(*) FROM v a JOIN v b ON a.id = b.id";
    assert_eq!(one(&mut s, join), "2");
    let union = "SELECT string_agg(a::text, ',' ORDER BY a) \
                 FROM (SELECT id a FROM v UNION SELECT x FROM v) u";
    assert_eq!(one(&mut s, union), "1,2,10,20");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A view's columns are distinct, and `*` over a USING or NATURAL join
/// lists the shared column once, first. SPG built `id, x, id, x` for
/// `SELECT * FROM t t1 JOIN t t2 USING (id)`.
#[test]
fn a_view_lists_each_column_once() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (id int, x int)",
        "CREATE TABLE u (id int, y int)",
        "CREATE VIEW vu AS SELECT * FROM t JOIN u USING (id)",
        "CREATE VIEW vn AS SELECT * FROM t NATURAL JOIN u",
        "CREATE VIEW vl AS SELECT * FROM t LEFT JOIN u USING (id)",
        "CREATE VIEW vf AS SELECT * FROM t FULL JOIN u USING (id)",
        "CREATE VIEW vr AS SELECT * FROM t RIGHT JOIN u USING (id)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, dup) in [
        ("CREATE VIEW vd AS SELECT 1 AS a, 2 AS a", "a"),
        (
            "CREATE VIEW vk AS SELECT * FROM t t1 JOIN t t2 USING (id)",
            "x",
        ),
        (
            "CREATE VIEW vs AS SELECT t.*, u.* FROM t JOIN u USING (id)",
            "id",
        ),
        ("CREATE VIEW vc2 (a, a) AS SELECT 1, 2", "a"),
    ] {
        let want = format!("42701 column \"{dup}\" specified more than once");
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    for v in ["vu", "vn", "vl", "vf"] {
        let sql = format!(
            "SELECT string_agg(column_name, ',' ORDER BY ordinal_position) \
             FROM information_schema.columns WHERE table_name = '{v}'"
        );
        assert_eq!(one(&mut s, &sql), "id,x,y", "{v}");
    }
    let def = |v: &str| format!("SELECT pg_get_viewdef('{v}')");
    let vu = " SELECT t.id,\n    t.x,\n    u.y\n   FROM (t\n     JOIN u USING (id));";
    let vf = " SELECT id,\n    t.x,\n    u.y\n   FROM (t\n     FULL JOIN u USING (id));";
    assert_eq!(one(&mut s, &def("vu")), vu);
    assert_eq!(one(&mut s, &def("vf")), vf);
    let vr = " SELECT u.id,\n    t.x,\n    u.y\n   FROM (t\n     RIGHT JOIN u USING (id));";
    assert_eq!(one(&mut s, &def("vr")), vr);
    child.kill().unwrap();
    child.wait().unwrap();
}
