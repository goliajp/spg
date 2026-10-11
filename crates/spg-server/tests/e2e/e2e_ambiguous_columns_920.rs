//! 9.2.0 — a bare name two of a statement's tables have is refused as
//! ambiguous before any row is read. `UPDATE lj SET val = vals FROM lk
//! WHERE id = 1` answered `UPDATE 2`, and over empty tables `SELECT 1 FROM
//! lj, lk WHERE id = 1` answered no rows. A USING or NATURAL join merges
//! the name, an output name orders, and a subquery's own table answers
//! first. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_name_two_tables_have_is_ambiguous() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE lj (id int, val int, name text)");
    ok(&mut s, "CREATE TABLE lk (id int, vals int)");
    let refused = [
        "SELECT 1 FROM lj, lk WHERE id = 1",
        "SELECT id FROM lj JOIN lk ON lk.id = lj.id",
        "SELECT count(*) FROM lj, lk GROUP BY id",
        "UPDATE lj SET val = vals FROM lk WHERE id = 1",
        "UPDATE lj SET val = id FROM lk WHERE lk.id = lj.id",
        "UPDATE lj SET val = vals FROM lk WHERE lk.id = lj.id RETURNING id, val",
    ];
    for round in ["empty", "with rows"] {
        if round != "empty" {
            ok(&mut s, "INSERT INTO lj VALUES (1, 2, 'a'), (2, 3, 'b')");
            ok(&mut s, "INSERT INTO lk VALUES (1, 10), (2, 20)");
        }
        for sql in refused {
            assert_eq!(
                err(&mut s, sql),
                "42702 column reference \"id\" is ambiguous",
                "{sql} {round}"
            );
        }
    }
    for (sql, want) in [
        ("SELECT id FROM lj JOIN lk USING (id) ORDER BY id", "1,2"),
        ("SELECT id FROM lj NATURAL JOIN lk ORDER BY id", "1,2"),
        (
            "SELECT lj.id AS id FROM lj JOIN lk ON lk.id = lj.id ORDER BY id",
            "1,2",
        ),
        (
            "SELECT val FROM lj, lk WHERE lk.id = lj.id ORDER BY val",
            "2,3",
        ),
        (
            "SELECT 1 FROM lj WHERE EXISTS (SELECT 1 FROM lk WHERE id = 2)",
            "1,1",
        ),
        (
            "UPDATE lj SET val = 1 WHERE id = 1 RETURNING id, old.val, new.val",
            "1|2|1",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
