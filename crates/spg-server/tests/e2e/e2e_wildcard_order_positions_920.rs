//! 9.2.0 — `ORDER BY <n>` counts the columns a `*` expands to. It was
//! looked up in the select list as written, where `*` is one item, so
//! `SELECT * FROM w ORDER BY 1` sorted by the constant 1 and the rows came
//! back as stored, outside a transaction and in one alike for a join.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_position_counts_the_columns_a_star_expands_to() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE w (id int, b int)",
        "INSERT INTO w VALUES (8, 1), (3, 2), (4, 3)",
        "CREATE TABLE z (k int)",
        "INSERT INTO z VALUES (1)",
        "CREATE TABLE y (id int, c int)",
        "INSERT INTO y VALUES (3, 9), (8, 7), (5, 8)",
        "CREATE TABLE v (id int, b int)",
        "INSERT INTO v VALUES (3, 5), (8, 6)",
    ] {
        ok(&mut s, sql);
    }
    let cases = [
        ("SELECT * FROM w ORDER BY 1", "3|2,4|3,8|1"),
        ("SELECT * FROM w ORDER BY 2 DESC", "4|3,3|2,8|1"),
        ("SELECT w.* FROM w ORDER BY 1", "3|2,4|3,8|1"),
        ("SELECT * FROM w, z ORDER BY 1", "3|2|1,4|3|1,8|1|1"),
        ("SELECT * FROM z, w ORDER BY 2", "1|3|2,1|4|3,1|8|1"),
        (
            "SELECT *, b + 1 FROM w ORDER BY 3 DESC",
            "4|3|4,3|2|3,8|1|2",
        ),
        // a constant item sorts nothing; the next key decides
        ("SELECT *, 5 FROM w ORDER BY 3, 1", "3|2|5,4|3|5,8|1|5"),
        (
            "SELECT *, unnest(ARRAY[2, 1]) AS u FROM w ORDER BY 3, 1",
            "3|2|1,4|3|1,8|1|1,3|2|2,4|3|2,8|1|2",
        ),
        ("SELECT *, 1 FROM w ORDER BY 3, 1", "3|2|1,4|3|1,8|1|1"),
        (
            "SELECT * FROM (SELECT * FROM w) q, z ORDER BY 2 DESC",
            "4|3|1,3|2|1,8|1|1",
        ),
        // a subquery's own positions, which its sort reads before the rows
        // are kept, with or without a `*`
        (
            "SELECT * FROM (SELECT id, b FROM w ORDER BY 2 DESC) q",
            "4|3,3|2,8|1",
        ),
        (
            "SELECT * FROM (SELECT * FROM w ORDER BY 2 DESC) q",
            "4|3,3|2,8|1",
        ),
        (
            "SELECT * FROM (SELECT id, 5 FROM w ORDER BY 2, 1 DESC) q",
            "8|5,4|5,3|5",
        ),
        // a USING or NATURAL join's shared column is counted once, first
        (
            "SELECT * FROM w JOIN y USING (id) ORDER BY 3 DESC",
            "3|2|9,8|1|7",
        ),
        ("SELECT * FROM w NATURAL JOIN y ORDER BY 3", "8|1|7,3|2|9"),
        (
            "SELECT * FROM w JOIN y USING (id) JOIN v USING (id) ORDER BY 4 DESC",
            "8|1|7|6,3|2|9|5",
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "BEGIN");
    for (sql, want) in cases {
        assert_eq!(one(&mut s, sql), want, "in a transaction: {sql}");
    }
    ok(&mut s, "COMMIT");
    for (sql, at) in [
        ("SELECT * FROM w ORDER BY 3", "3"),
        ("SELECT id FROM w ORDER BY id, 3", "3"),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42P10"), "{sql}");
        assert_eq!(
            field(&e.body, b'M').as_deref(),
            Some("ORDER BY position 3 is not in select list"),
            "{sql}"
        );
        let want = (sql.rfind(at).unwrap() + 1).to_string();
        assert_eq!(field(&e.body, b'P'), Some(want), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
