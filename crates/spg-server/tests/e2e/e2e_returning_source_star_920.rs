//! 9.2.0 — RETURNING's `*` over an UPDATE's FROM or a DELETE's USING is
//! the target's columns and then each source's, and `s.*` is a source's
//! own. `*` gave the target's alone, and `DELETE FROM v USING w …
//! RETURNING w.*` answered with v's row. A source column read by
//! qualifier is named by its column. Expected values are PostgreSQL
//! 18.6's.

use crate::e2e_array_type_oids_v7400::row_description;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn returning_star_reads_the_sources_too() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE v (id int, b int)",
        "INSERT INTO v VALUES (3, 5), (8, 6)",
        "CREATE TABLE w (id int, c int)",
        "INSERT INTO w VALUES (3, 9), (8, 1)",
        "CREATE TABLE y (id int, d int)",
        "INSERT INTO y VALUES (3, 4)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "UPDATE v SET b = 2 FROM w WHERE v.id = w.id AND w.id = 8 RETURNING *",
            "8|2|8|1",
        ),
        (
            "UPDATE v SET b = 1 FROM w WHERE v.id = w.id AND w.id = 8 RETURNING v.*, w.*",
            "8|1|8|1",
        ),
        (
            "UPDATE v SET b = 7 FROM w, (SELECT 1 AS k) z WHERE v.id = w.id AND w.id = 3 \
             RETURNING *",
            "3|7|3|9|1",
        ),
        (
            "DELETE FROM v USING w WHERE v.id = w.id AND w.id = 3 RETURNING w.*",
            "3|9",
        ),
        ("INSERT INTO v VALUES (3, 5) RETURNING id", "3"),
        (
            "DELETE FROM v USING w JOIN y USING (id) WHERE v.id = w.id RETURNING *",
            "3|5|3|9|4",
        ),
        (
            "DELETE FROM v USING w AS q WHERE v.id = q.id RETURNING *, q.c",
            "8|1|8|1|1",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "INSERT INTO v VALUES (3, 7)");
    let names: Vec<String> = row_description(
        &mut s,
        "DELETE FROM v USING w WHERE v.id = w.id RETURNING v.*, w.c, *",
    )
    .into_iter()
    .map(|(n, _)| n)
    .collect();
    assert_eq!(names, ["id", "b", "c", "id", "b", "id", "c"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
