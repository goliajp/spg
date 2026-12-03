//! 9.2.0 — `b.*` is the row of `b` where `b` has a column of that name too:
//! an aggregate, a window function, GROUP BY and a stored view read the
//! column, and `ROW(b.*)` nested the row in place of it. A qualifier in a
//! JOIN's ON names the outer item when the inner one of its name is joined
//! later. Expected values are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const STEPS: &[&str] = &[
    "CREATE TABLE nq (a int, b text)",
    "INSERT INTO nq VALUES (1, 'x'), (2, 'y')",
    "CREATE TABLE nr (a int, c text)",
    "INSERT INTO nr VALUES (1, 'p'), (20, 'q')",
    "CREATE TABLE m (m int, n text)",
    "INSERT INTO m VALUES (1, 'm1')",
    "CREATE VIEW w4 AS SELECT b.*::text AS t FROM nq b",
    "CREATE VIEW w5 AS SELECT row_to_json(b.*) AS t FROM nq b",
    "CREATE VIEW w6 AS SELECT count(*) AS c, b.*::text AS u FROM nq b GROUP BY b.*",
];

#[test]
fn a_row_star_is_the_row_beside_a_column_of_its_name() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = ChildGuard(child);
    for sql in STEPS {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT row(b.*) FROM nq b ORDER BY a", "(1,x),(2,y)"),
        ("SELECT row(m.*) FROM m", "(1,m1)"),
        (
            "SELECT row_to_json(row(m.*)) FROM m",
            r#"{"f1":1,"f2":"m1"}"#,
        ),
        ("SELECT coalesce(row(m.*), NULL) FROM m", "(1,m1)"),
        (
            "SELECT string_agg(b.*::text, ';' ORDER BY b.*::text DESC) FROM nq b",
            "(2,y);(1,x)",
        ),
        (
            "SELECT b.*::text, count(*) FROM nq b GROUP BY b.* ORDER BY 1",
            "(1,x)|1,(2,y)|1",
        ),
        (
            "SELECT array_agg(b.* ORDER BY a) FROM nq b",
            r#"{"(1,x)","(2,y)"}"#,
        ),
        (
            "SELECT first_value(b.*) OVER (ORDER BY a) FROM nq b",
            "(1,x),(1,x)",
        ),
        (
            "SELECT count(DISTINCT b.*) FROM (SELECT 1 a, 'x' b UNION ALL SELECT 2, 'x') b",
            "2",
        ),
        ("SELECT * FROM w4 ORDER BY 1", "(1,x),(2,y)"),
        ("SELECT t ->> 'b' FROM w5 ORDER BY 1", "x,y"),
        ("SELECT * FROM w6 ORDER BY 2", "1|(1,x),1|(2,y)"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let def = one(&mut s, "SELECT pg_get_viewdef('w4')");
    assert!(def.contains("(b.*)::text AS t"), "{def}");
}

#[test]
fn an_on_reads_the_outer_item_a_later_join_is_named_as() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = ChildGuard(child);
    for sql in STEPS {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT (SELECT count(*) FROM nr b JOIN nr y ON c.a = 1 JOIN nr c ON true) \
             FROM (SELECT 1 a) c",
            "8",
        ),
        (
            "SELECT (SELECT string_agg(c.c, ';' ORDER BY c.c) FROM nr b JOIN nr y ON c.k = 'k1' \
             JOIN nr c ON c.a = b.a AND c.a = y.a) FROM (SELECT 'k1' k) c",
            "p;q",
        ),
        (
            "SELECT (SELECT count(*) FROM nr c, nr b JOIN nr y ON c.k = 'k1') \
             FROM (SELECT 'k1' k) c",
            "8",
        ),
        (
            "SELECT (SELECT string_agg(l.k || c.c, ';' ORDER BY c.c) FROM nr b \
             JOIN LATERAL (SELECT c.k) l ON true JOIN nr c ON c.a = b.a) FROM (SELECT 'k1' k) c",
            "k1p;k1q",
        ),
        // its row too
        (
            "SELECT c.a, (SELECT count(*) FROM nq x JOIN nr y ON c IS NOT NULL JOIN nr c ON true) \
             FROM nq c ORDER BY 1",
            "1|8,2|8",
        ),
        (
            "SELECT (SELECT string_agg(o.c, ';' ORDER BY o.a) FROM nq x \
             JOIN nr y ON o::text = '(1,x)' AND y.a = x.a JOIN nr o ON o.a = x.a) FROM nq o",
            "p,NULL",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}
