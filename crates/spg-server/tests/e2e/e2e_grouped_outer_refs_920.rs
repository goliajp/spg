//! 9.2.0 — a subquery in a grouped statement reads an outer grouping key
//! however it qualifies it. Grouped by `val`, `(SELECT count(*) FROM lk
//! WHERE lk.vals = lj.val)` said `missing FROM-clause entry for table
//! "lj"`, in the select list, HAVING and ORDER BY alike; only the key's
//! own spelling worked. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_subquery_reads_an_outer_grouping_key() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE lj (id int, val int, name text)",
        "CREATE TABLE lk (id int, vals int)",
        "CREATE TABLE lm (val int)",
        "INSERT INTO lj VALUES (1, 2, 'a'), (2, 3, 'b'), (3, 3, 'c')",
        "INSERT INTO lk VALUES (1, 2), (2, 3), (3, 3)",
        "INSERT INTO lm VALUES (7), (9)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT val, (SELECT count(*) FROM lk WHERE lk.vals = lj.val) FROM lj \
             GROUP BY val ORDER BY 1",
            "2|1,3|2",
        ),
        (
            "SELECT val, (SELECT count(*) FROM lk WHERE lk.vals = x.val) FROM lj x \
             GROUP BY val ORDER BY 1",
            "2|1,3|2",
        ),
        (
            "SELECT val, count(*) FROM lj GROUP BY val \
             HAVING count(*) >= (SELECT count(*) FROM lk WHERE lk.vals = lj.val) ORDER BY 1",
            "2|1,3|2",
        ),
        (
            "SELECT val FROM lj GROUP BY val \
             ORDER BY (SELECT count(*) FROM lk WHERE lk.vals = lj.val) DESC, 1",
            "3,2",
        ),
        (
            "SELECT val, (SELECT (SELECT count(*) FROM lk WHERE lk.vals = lj.val)) FROM lj \
             GROUP BY val ORDER BY 1",
            "2|1,3|2",
        ),
        (
            "SELECT lj.val, (SELECT count(*) FROM lk WHERE lk.vals = lj.val) FROM lj \
             JOIN lk k2 ON k2.id = lj.id GROUP BY lj.val ORDER BY 1",
            "2|1,3|2",
        ),
        // a subquery's own `lj` hides the outer one
        (
            "SELECT val, (SELECT max(lj.val) FROM lm lj) FROM lj GROUP BY val ORDER BY 1",
            "2|9,3|9",
        ),
        (
            "SELECT val, (SELECT lj.val FROM lm lj ORDER BY 1 DESC LIMIT 1) FROM lj \
             GROUP BY val ORDER BY 1",
            "2|9,3|9",
        ),
        (
            "SELECT val, (SELECT count(*) FROM lm lj WHERE lj.val > 8) FROM lj \
             GROUP BY val ORDER BY 1",
            "2|1,3|1",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
