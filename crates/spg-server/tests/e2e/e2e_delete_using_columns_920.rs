//! 9.2.0 — `DELETE … USING` resolves its WHERE in the scope it was
//! written in. The parser folds that WHERE into an EXISTS over the USING
//! list, where a bare `id` is the USING table's, so `DELETE FROM lj USING
//! lk WHERE id = 1` deleted every row of lj whenever lk held an id of 1
//! instead of being refused as ambiguous, and a misspelt column deleted
//! nothing over an empty table. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_delete_using_resolves_its_written_where() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE lj (id int, val int, name text)");
    ok(&mut s, "CREATE TABLE lk (id int, vals int)");
    let refused = [
        (
            "DELETE FROM lj USING lk WHERE id = 1",
            "42702 column reference \"id\" is ambiguous",
        ),
        (
            "DELETE FROM lj USING lk WHERE lk.idd = lj.id",
            "42703 column lk.idd does not exist",
        ),
        (
            "DELETE FROM lj USING lk WHERE vls = 1",
            "42703 column \"vls\" does not exist",
        ),
    ];
    for round in ["empty", "with rows"] {
        if round != "empty" {
            ok(
                &mut s,
                "INSERT INTO lj VALUES (1, 2, 'a'), (2, 3, 'b'), (3, 4, 'c')",
            );
            ok(&mut s, "INSERT INTO lk VALUES (1, 10), (2, 20)");
        }
        for (sql, want) in refused {
            assert_eq!(err(&mut s, sql), want, "{sql} {round}");
        }
    }
    assert_eq!(one(&mut s, "SELECT count(*) FROM lj"), "3");
    assert_eq!(
        one(
            &mut s,
            "DELETE FROM lj x USING lk WHERE lk.id = x.id AND val = 2 RETURNING x.id"
        ),
        "1"
    );
    // a subquery written by the user keeps its own scope
    ok(
        &mut s,
        "DELETE FROM lj WHERE EXISTS (SELECT 1 FROM lk WHERE id = 2)",
    );
    assert_eq!(one(&mut s, "SELECT count(*) FROM lj"), "0");
    child.kill().unwrap();
    child.wait().unwrap();
}
