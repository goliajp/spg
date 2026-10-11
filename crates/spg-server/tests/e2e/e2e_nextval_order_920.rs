//! 9.2.0 — a select-list `nextval` under ORDER BY draws as PostgreSQL
//! 18.6 draws it: after WHERE and the sort, one value per row in the
//! sorted order, through the end of LIMIT, OFFSET's rows included. It
//! was drawn while the rows were read, between the WHERE's draws and
//! before the sort, so the numbers came out interleaved and unordered.

use crate::e2e_array_type_oids_v7400::row_description;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_drawing_item_draws_in_sorted_order() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t (x int, y text)");
    ok(&mut s, "INSERT INTO t VALUES (2, 'b'), (1, 'a'), (3, 'c')");
    for (n, sql, want, after) in [
        (
            1,
            "SELECT x, nextval('s1') FROM t WHERE nextval('s1') > 0 ORDER BY x DESC",
            "3|4,2|5,1|6",
            "7",
        ),
        (
            2,
            "SELECT x, nextval('s2') FROM t ORDER BY x LIMIT 2",
            "1|1,2|2",
            "3",
        ),
        // a key that draws is drawn once per row, as the rows are read
        (
            3,
            "SELECT x, nextval('s3') FROM t ORDER BY 2 DESC",
            "3|3,1|2,2|1",
            "4",
        ),
        (
            4,
            "SELECT x FROM t ORDER BY nextval('s4') DESC",
            "3,1,2",
            "4",
        ),
        (
            5,
            "SELECT x, nextval('s5'), nextval('s5') FROM t ORDER BY x OFFSET 1",
            "2|3|4,3|5|6",
            "7",
        ),
        (
            6,
            "SELECT *, nextval('s6') FROM t ORDER BY y DESC LIMIT 2",
            "3|c|1,2|b|2",
            "3",
        ),
        (
            8,
            "SELECT x, nextval('s8') FROM t ORDER BY x LIMIT 1 OFFSET 1",
            "2|2",
            "3",
        ),
        (
            9,
            "SELECT *, nextval('s9') FROM t ORDER BY 3 DESC",
            "3|c|3,1|a|2,2|b|1",
            "4",
        ),
        (
            10,
            "SELECT t.*, nextval('s10') AS n FROM t ORDER BY n DESC LIMIT 2",
            "3|c|3,1|a|2",
            "4",
        ),
    ] {
        ok(&mut s, &format!("CREATE SEQUENCE s{n}"));
        assert_eq!(one(&mut s, sql), want, "{sql}");
        assert_eq!(
            one(&mut s, &format!("SELECT nextval('s{n}')")),
            after,
            "{sql}"
        );
    }
    ok(&mut s, "CREATE SEQUENCE s7");
    let names: Vec<String> = row_description(
        &mut s,
        "SELECT x, 1 + 1, nextval('s7'), nextval('s7') AS n, t.* FROM t ORDER BY x OFFSET 1",
    )
    .into_iter()
    .map(|(name, _)| name)
    .collect();
    assert_eq!(names, ["x", "?column?", "nextval", "n", "x", "y"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
