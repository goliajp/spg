//! 9.2.0 — `SELECT *` over a USING join. Outside a transaction the
//! streaming path read the join without its merge, so `SELECT * FROM w
//! JOIN y USING (id)` answered `id, b, id, c`; a third FROM item with an
//! `id` dropped that column instead, and a chain of three or more joins
//! was reordered and lost the merge. A join binds tighter than a comma, so
//! `v, w JOIN y USING (id)` merges `w.id` with `y.id` alone and a bare
//! `id` there is ambiguous. Expected values are PostgreSQL 18.6's.

use crate::e2e_array_type_oids_v7400::row_description;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_using_join_merges_its_own_columns() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE w (id int, b int)",
        "INSERT INTO w VALUES (8, 1), (3, 2), (4, 3)",
        "CREATE TABLE y (id int, c int)",
        "INSERT INTO y VALUES (3, 9), (8, 7), (5, 8)",
        "CREATE TABLE v (id int, b int)",
        "INSERT INTO v VALUES (3, 5), (8, 6)",
        "CREATE TABLE f1 (id int)",
        "CREATE TABLE f2 (id int)",
        "CREATE TABLE f3 (id int)",
        "INSERT INTO f1 VALUES (1)",
        "INSERT INTO f2 VALUES (2)",
        "INSERT INTO f3 VALUES (2)",
        // statistics, so a chain of three is one the planner would reorder
        "ANALYZE",
    ] {
        ok(&mut s, sql);
    }
    let names = |s: &mut std::net::TcpStream, sql: &str| -> Vec<String> {
        row_description(s, sql)
            .into_iter()
            .map(|(n, _)| n)
            .collect()
    };
    assert_eq!(
        names(&mut s, "SELECT * FROM w JOIN y USING (id)"),
        ["id", "b", "c"]
    );
    assert_eq!(
        names(&mut s, "SELECT * FROM v, w JOIN y USING (id)"),
        ["id", "b", "id", "b", "c"]
    );
    for (sql, want) in [
        (
            "SELECT * FROM w JOIN y USING (id) ORDER BY 1",
            "3|2|9,8|1|7",
        ),
        (
            "SELECT * FROM w JOIN y USING (id), v ORDER BY 1, 4",
            "3|2|9|3|5,3|2|9|8|6,8|1|7|3|5,8|1|7|8|6",
        ),
        (
            "SELECT * FROM v, w JOIN y USING (id) ORDER BY 1, 3",
            "3|5|3|2|9,3|5|8|1|7,8|6|3|2|9,8|6|8|1|7",
        ),
        (
            "SELECT * FROM w JOIN y USING (id) JOIN v ON v.id = w.id ORDER BY 1",
            "3|2|9|3|5,8|1|7|8|6",
        ),
        (
            "SELECT * FROM w JOIN y USING (id) JOIN v USING (id) ORDER BY 1",
            "3|2|9|5,8|1|7|6",
        ),
        (
            "SELECT w.*, y.* FROM w JOIN y USING (id) ORDER BY 3",
            "3|2|3|9,8|1|8|7",
        ),
        (
            "SELECT v.id, w.id, y.id FROM v, w JOIN y USING (id) ORDER BY 1, 2",
            "3|3|3,3|8|8,8|3|3,8|8|8",
        ),
        ("SELECT count(*) FROM w JOIN y USING (id), v", "4"),
        // a FULL join's merged column is what the next USING joins on
        (
            "SELECT * FROM f1 FULL JOIN f2 USING (id) JOIN f3 USING (id)",
            "2",
        ),
        ("SELECT * FROM f1 NATURAL LEFT JOIN f2", "1"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let sql = "SELECT id FROM w JOIN y USING (id), v";
    let msgs = query(&mut s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    assert_eq!(field(&e.body, b'C').as_deref(), Some("42702"));
    assert_eq!(field(&e.body, b'P').as_deref(), Some("8"));
    child.kill().unwrap();
    child.wait().unwrap();
}
