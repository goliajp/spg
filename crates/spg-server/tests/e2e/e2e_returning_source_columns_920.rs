//! 9.2.0 — RETURNING names a column of an UPDATE's FROM or a DELETE's
//! USING without its table. `DELETE FROM lj USING lk … RETURNING lj.id,
//! vals` said `column "vals" does not exist`, and `RETURNING id`, which
//! both tables have, deleted the rows instead of being refused as
//! ambiguous. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn returning_reads_a_source_column_bare() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE lj (id int, val int, name text)",
        "CREATE TABLE lk (id int, vals int)",
        "INSERT INTO lj VALUES (1, 2, 'a'), (2, 3, 'b'), (3, 4, 'c')",
        "INSERT INTO lk VALUES (1, 10), (2, 20)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(
            &mut s,
            "DELETE FROM lj USING lk WHERE lk.id = lj.id RETURNING id"
        ),
        "42702 column reference \"id\" is ambiguous"
    );
    assert_eq!(one(&mut s, "SELECT count(*) FROM lj"), "3");
    for (sql, want) in [
        (
            "WITH d AS (DELETE FROM lj USING lk WHERE lk.id = lj.id AND vals > 15 \
             RETURNING vals) SELECT vals FROM d",
            "20",
        ),
        (
            "UPDATE lj SET val = 9 FROM lk WHERE lk.id = lj.id RETURNING lj.id, vals, val",
            "1|10|9",
        ),
        (
            "DELETE FROM lj USING lk WHERE lk.id = lj.id RETURNING vals + 1 AS v, name",
            "11|a",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
