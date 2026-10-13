//! 9.2.0 — PostgreSQL 18's named NOT NULL constraints: a table-level
//! `[CONSTRAINT n] NOT NULL col`, `ALTER TABLE … ADD CONSTRAINT n NOT NULL
//! col`, and DROP / RENAME CONSTRAINT on one. SPG refused the first two as
//! syntax errors and could neither drop nor rename a NOT NULL by name.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::{across_restarts, err, start};
use crate::e2e_table_locks_920::unique_dir;

const NAMES: &str = "SELECT conname FROM pg_constraint WHERE conrelid = 't'::regclass ORDER BY 1";

#[test]
fn a_not_null_constraint_has_a_name() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE t (a int, b int, CONSTRAINT mynn NOT NULL b)",
    );
    assert_eq!(
        rows(
            &mut s,
            "SELECT conname, contype, pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid = 't'::regclass ORDER BY 1"
        ),
        "mynn|n|NOT NULL b\n"
    );
    assert!(err(&mut s, "INSERT INTO t VALUES (1, NULL)").contains("violates not-null constraint"));
    ok(&mut s, "ALTER TABLE t ADD CONSTRAINT ann NOT NULL a");
    assert_eq!(rows(&mut s, NAMES), "ann\nmynn\n");
    assert!(err(&mut s, "INSERT INTO t VALUES (NULL, 1)").contains("violates not-null constraint"));
    ok(&mut s, "ALTER TABLE t ALTER COLUMN a DROP NOT NULL");
    assert_eq!(rows(&mut s, NAMES), "mynn\n");
    for sql in [
        "ALTER TABLE t DROP CONSTRAINT mynn",
        "INSERT INTO t VALUES (NULL, NULL)",
        "DELETE FROM t",
        "ALTER TABLE t ALTER COLUMN b SET NOT NULL",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(rows(&mut s, NAMES), "t_b_not_null\n");
    ok(
        &mut s,
        "ALTER TABLE t RENAME CONSTRAINT t_b_not_null TO bnn",
    );
    ok(&mut s, "CREATE TABLE u (k int, NOT NULL k)");
    drop(s);
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(rows(s, NAMES), "bnn\n");
        assert_eq!(
            rows(
                s,
                "SELECT conname FROM pg_constraint WHERE conrelid = 'u'::regclass"
            ),
            "u_k_not_null\n"
        );
    });
    let _ = child.kill();
    let _ = child.wait();
}
