//! 9.2.0 — over a join, a bare name only one table has is that table's
//! column to GROUP BY. `SELECT lj.val, count(*) FROM lj JOIN lk ON …
//! GROUP BY val` said `missing FROM-clause entry for table "lj"`, and
//! `SELECT val … GROUP BY lj.val` said `column "val" does not exist`. A
//! name two tables have is still ambiguous. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_bare_key_over_a_join_is_its_only_owners() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE lj (id int, val int, name text)",
        "CREATE TABLE lk (id int, vals int)",
        "CREATE TABLE lm (k int, w int)",
        "INSERT INTO lj VALUES (1, 2, 'a'), (2, 3, 'b'), (3, 3, 'c')",
        "INSERT INTO lk VALUES (1, 2), (2, 3), (3, 3)",
        "INSERT INTO lm VALUES (1, 5), (2, 6)",
    ] {
        ok(&mut s, sql);
    }
    let on = "FROM lj JOIN lk ON lk.id = lj.id";
    for (sql, want) in [
        (
            format!("SELECT lj.val, count(*) {on} GROUP BY val ORDER BY 1"),
            "2|1,3|2",
        ),
        (
            format!("SELECT val, count(*) {on} GROUP BY lj.val ORDER BY 1"),
            "2|1,3|2",
        ),
        (
            format!("SELECT vals, count(*) {on} GROUP BY lk.vals ORDER BY 1"),
            "2|1,3|2",
        ),
        (
            format!("SELECT lj.val, lk.vals {on} GROUP BY val, vals ORDER BY 1, 2"),
            "2|2,3|3",
        ),
        (
            "SELECT a.val, count(*) FROM lj a JOIN lk b ON b.id = a.id GROUP BY val ORDER BY 1"
                .into(),
            "2|1,3|2",
        ),
        (
            "SELECT val, count(*) FROM lj LEFT JOIN lm ON lm.k = lj.id GROUP BY lj.val ORDER BY 1"
                .into(),
            "2|1,3|2",
        ),
        (
            format!("SELECT val, sum(w) {on} JOIN lm ON lm.k = lj.id GROUP BY lj.val ORDER BY 1"),
            "2|5,3|6",
        ),
        (
            format!("SELECT lj.val AS vals, count(*) {on} GROUP BY lj.val ORDER BY vals"),
            "2|1,3|2",
        ),
        (
            format!(
                "SELECT val, (SELECT count(*) FROM lm WHERE lm.k = lj.val) {on} \
                 GROUP BY val ORDER BY 1"
            ),
            "2|1,3|0",
        ),
    ] {
        assert_eq!(one(&mut s, &sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            format!("SELECT id, count(*) {on} GROUP BY id"),
            "42702 column reference \"id\" is ambiguous",
        ),
        (
            format!("SELECT name, count(*) {on} GROUP BY val"),
            "42803 column \"lj.name\" must appear in the GROUP BY clause or be used in an \
             aggregate function",
        ),
    ] {
        assert_eq!(err(&mut s, &sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
