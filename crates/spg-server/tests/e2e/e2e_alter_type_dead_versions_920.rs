//! 9.2.0 — a column's type changed after an UPDATE or a DELETE still
//! checkpoints. The rewrite left the versions those statements replaced
//! holding values of the old type, and the checkpoint, which writes every
//! version by the column's type, panicked on them: every CHECKPOINT after
//! that dropped the session and none was ever taken.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_type_change_after_updates_still_checkpoints() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE ad (k int, b text, f text NOT NULL, g text)",
    );
    ok(
        &mut s,
        "INSERT INTO ad VALUES (1, 'a', '1', '5'), (2, 'b', 'x', '6'), (3, 'c', '3', '7')",
    );
    ok(&mut s, "UPDATE ad SET b = 'z' WHERE k = 1");
    ok(&mut s, "DELETE FROM ad WHERE k = 2");
    ok(
        &mut s,
        "ALTER TABLE ad ALTER COLUMN f TYPE int USING f::int",
    );
    ok(&mut s, "BEGIN");
    ok(&mut s, "UPDATE ad SET g = '8' WHERE k = 3");
    ok(
        &mut s,
        "ALTER TABLE ad ALTER COLUMN g TYPE int USING g::int",
    );
    ok(&mut s, "COMMIT");
    ok(&mut s, "BEGIN");
    ok(&mut s, "UPDATE ad SET b = 'y'");
    ok(&mut s, "ALTER TABLE ad ALTER COLUMN b TYPE varchar(3)");
    ok(&mut s, "ROLLBACK");
    // a version the transaction replaced, whose value does not convert
    ok(&mut s, "CREATE TABLE ae (k int, h text)");
    ok(&mut s, "INSERT INTO ae VALUES (1, 'x')");
    ok(&mut s, "BEGIN");
    ok(&mut s, "UPDATE ae SET h = '4'");
    ok(
        &mut s,
        "ALTER TABLE ae ALTER COLUMN h TYPE int USING h::int",
    );
    ok(&mut s, "COMMIT");
    ok(&mut s, "CHECKPOINT");
    let rows = "SELECT string_agg(k || '|' || b || '|' || f || '|' || g || '|' || pg_typeof(b), ',' ORDER BY k) FROM ad";
    let want = "1|z|1|5|text,3|c|3|8|text";
    assert_eq!(one(&mut s, "SELECT h + 1 FROM ae"), "5");
    assert_eq!(one(&mut s, rows), want);
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, rows), want);
    });
    let _ = child.kill();
    let _ = child.wait();
}
