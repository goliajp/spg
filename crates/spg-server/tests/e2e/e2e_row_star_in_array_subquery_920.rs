//! 9.2.0 — `ROW(t.*)` inside a query nested in another one's FROM, WITH or
//! set operation: `ARRAY(SELECT ROW(t.*) FROM d1 t)`, a derived table, a
//! WITH query, the second arm of a UNION. PostgreSQL 18.6 expands `t.*`
//! into `t`'s columns there too; SPG looked `t` up among the enclosing
//! query's FROM items, did not find it and kept the whole row as one
//! field, so each element came out as `("(1,x)")`. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_row_star_in_a_nested_query_expands_against_its_own_from() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE d1 (a int, b text)",
        "INSERT INTO d1 VALUES (1, 'x'), (2, 'y')",
        "CREATE TABLE d2 (p int, q text, r bool)",
        "INSERT INTO d2 VALUES (7, 'z', true)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT array(SELECT row(t.*) FROM d1 t)",
            "{\"(1,x)\",\"(2,y)\"}\n",
        ),
        (
            "SELECT array(SELECT row(t.*)::text FROM d1 t)",
            "{\"(1,x)\",\"(2,y)\"}\n",
        ),
        (
            "SELECT array(SELECT row(t.*, 9) FROM d1 t)",
            "{\"(1,x,9)\",\"(2,y,9)\"}\n",
        ),
        ("SELECT (array(SELECT row(t.*) FROM d1 t))[1]", "(1,x)\n"),
        (
            "SELECT x FROM (SELECT row(t.*) AS x FROM d1 t) s ORDER BY 1",
            "(1,x)\n(2,y)\n",
        ),
        (
            "SELECT row(t.*)::text FROM d1 t WHERE a = 1 \
             UNION ALL SELECT row(u.*)::text FROM d2 u",
            "(1,x)\n(7,z,t)\n",
        ),
        (
            "WITH w AS (SELECT row(u.*) AS x FROM d2 u) SELECT x FROM w",
            "(7,z,t)\n",
        ),
        (
            "SELECT (SELECT array(SELECT row(u.*) FROM d2 u)) FROM d1 t WHERE a = 1",
            "{\"(7,z,t)\"}\n",
        ),
        (
            "SELECT s.x, row(t.*) FROM d1 t, \
             LATERAL (SELECT row(u.*) AS x FROM d2 u) s WHERE t.a = 2",
            "(7,z,t)|(2,y)\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
