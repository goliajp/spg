//! 9.2.0 — a view over a set operation, laid out as PostgreSQL 18.6 lays
//! it out: each arm on lines of its own and the operator between them on
//! a line of its own, the arms' columns named by their relation (`t.x`),
//! a later arm's columns named as the first arm's (`u.z AS x`), an untyped
//! string constant cast to text, an ORDER BY after the last arm, and a
//! nested operation in parentheses, indented eight more. SPG wrote the
//! stored body on one line.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_set_operation_view_is_laid_out() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (x int, y int)",
        "CREATE TABLE u (z int)",
        "CREATE VIEW w1 AS SELECT x FROM t UNION ALL SELECT z FROM u",
        "CREATE VIEW w2 AS SELECT x, y FROM t WHERE x > 1 UNION SELECT z, z FROM u",
        "CREATE VIEW w4 AS SELECT x FROM t UNION SELECT z FROM u ORDER BY 1",
        "CREATE VIEW w5 AS SELECT x AS k FROM t UNION SELECT z FROM u UNION SELECT 7",
        "CREATE VIEW w6 AS SELECT 'a'::text AS s UNION SELECT 'b'",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT pg_get_viewdef('w1'::regclass)",
            " SELECT t.x\n   FROM t\nUNION ALL\n SELECT u.z AS x\n   FROM u;",
        ),
        (
            "SELECT pg_get_viewdef('w2'::regclass)",
            " SELECT t.x,\n    t.y\n   FROM t\n  WHERE (t.x > 1)\nUNION\n SELECT u.z AS x,\n    u.z AS y\n   FROM u;",
        ),
        (
            "SELECT pg_get_viewdef('w4'::regclass)",
            " SELECT t.x\n   FROM t\nUNION\n SELECT u.z AS x\n   FROM u\n  ORDER BY 1;",
        ),
        (
            "SELECT pg_get_viewdef('w5'::regclass)",
            " SELECT t.x AS k\n   FROM t\nUNION\n SELECT u.z AS k\n   FROM u\nUNION\n SELECT 7 AS k;",
        ),
        (
            "SELECT pg_get_viewdef('w6'::regclass)",
            " SELECT 'a'::text AS s\nUNION\n SELECT 'b'::text AS s;",
        ),
        (
            "SELECT pg_get_viewdef('w2'::regclass, true)",
            " SELECT t.x,\n    t.y\n   FROM t\n  WHERE t.x > 1\nUNION\n SELECT u.z AS x,\n    u.z AS y\n   FROM u;",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    // a nested operation in parentheses, indented eight more
    for (name, body, want) in [
        (
            "v1",
            "SELECT 1 AS a INTERSECT SELECT 2 EXCEPT SELECT 3",
            "(\n         SELECT 1 AS a\n        INTERSECT\n         SELECT 2 AS a\n) EXCEPT\n SELECT 3 AS a;",
        ),
        (
            "v2",
            "SELECT 1 AS a UNION SELECT 2 INTERSECT SELECT 3",
            " SELECT 1 AS a\nUNION (\n         SELECT 2 AS a\n        INTERSECT\n         SELECT 3 AS a\n);",
        ),
        (
            "v3",
            "SELECT x FROM t UNION SELECT z FROM u UNION ALL SELECT 7",
            "(\n         SELECT t.x\n           FROM t\n        UNION\n         SELECT u.z AS x\n           FROM u\n) UNION ALL\n SELECT 7 AS x;",
        ),
        (
            "v6",
            "(SELECT 1 AS a UNION SELECT 2) INTERSECT (SELECT 3 EXCEPT SELECT 4)",
            "(\n         SELECT 1 AS a\n        UNION\n         SELECT 2 AS a\n) INTERSECT (\n         SELECT 3 AS a\n        EXCEPT\n         SELECT 4 AS a\n);",
        ),
        (
            "v7",
            "SELECT x FROM t INTERSECT SELECT z FROM u INTERSECT SELECT 7",
            " SELECT t.x\n   FROM t\nINTERSECT\n SELECT u.z AS x\n   FROM u\nINTERSECT\n SELECT 7 AS x;",
        ),
    ] {
        ok(&mut s, &format!("CREATE VIEW {name} AS {body}"));
        assert_eq!(
            one(
                &mut s,
                &format!("SELECT pg_get_viewdef('{name}'::regclass)")
            ),
            want,
            "{name}"
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
