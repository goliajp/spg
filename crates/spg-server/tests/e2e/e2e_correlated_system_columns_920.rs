//! 9.2.0 — a subquery reads the outer row's system columns. The outer
//! scan carried them only when the statement named one outside a
//! subquery, so `SELECT (SELECT lj.ctid FROM lk LIMIT 1) FROM lj` said
//! `missing FROM-clause entry for table "lj"` and `EXISTS (SELECT 1 FROM
//! lk WHERE lj.ctid = '(0,1)')` compared a tid with text. Expected values
//! are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_subquery_reads_the_outer_rows_system_columns() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE lj (id int, val int, name text)",
        "CREATE TABLE lk (id int, vals int)",
        "INSERT INTO lj VALUES (1, 2, 'a'), (2, 3, 'b'), (3, 3, 'c')",
        "INSERT INTO lk VALUES (1, 2), (2, 3), (3, 3)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT (SELECT lj.ctid FROM lk LIMIT 1) FROM lj ORDER BY 1",
            "(0,1),(0,2),(0,3)",
        ),
        (
            "SELECT (SELECT lj.ctid FROM lk LIMIT 1) c FROM lj ORDER BY c DESC",
            "(0,3),(0,2),(0,1)",
        ),
        (
            "SELECT id FROM lj ORDER BY (SELECT lj.ctid FROM lk LIMIT 1) DESC",
            "3,2,1",
        ),
        (
            "SELECT (SELECT lj.xmin IS NOT NULL FROM lk LIMIT 1) FROM lj LIMIT 1",
            "t",
        ),
        (
            "SELECT (SELECT lj.tableoid::regclass FROM lk LIMIT 1) FROM lj LIMIT 1",
            "lj",
        ),
        (
            "SELECT id FROM lj WHERE EXISTS (SELECT 1 FROM lk WHERE lj.ctid = '(0,1)')",
            "1",
        ),
        (
            "SELECT id FROM lj WHERE EXISTS \
             (SELECT 1 FROM lk WHERE lk.id = lj.id AND lj.ctid > '(0,1)') ORDER BY 1",
            "2,3",
        ),
        ("SELECT x.id FROM lj x WHERE (SELECT x.ctid) = '(0,2)'", "2"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
