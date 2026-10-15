//! 9.2.0 — `NOT NULL … NO INHERIT`, which PostgreSQL 18 writes in a dump of
//! such a table: the constraint is its table's alone, so a child table
//! does not take it, `pg_constraint.connoinherit` and
//! `pg_get_constraintdef` say so, and adding it again the other way round,
//! or on a partitioned table, is refused. SPG answered a syntax error.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_not_null_no_inherit_stays_with_its_table() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE p (a int NOT NULL NO INHERIT, b int CONSTRAINT bnn NOT NULL NO INHERIT, c int NOT NULL)",
        "CREATE TABLE ch () INHERITS (p)",
        "INSERT INTO ch VALUES (NULL, NULL, 1)",
        "CREATE TABLE q (x int)",
        "ALTER TABLE q ALTER COLUMN x SET NOT NULL",
        "CREATE TABLE pt (a int) PARTITION BY RANGE (a)",
        "CREATE TABLE p3 (a int)",
        "CREATE TABLE c3 () INHERITS (p3)",
        "ALTER TABLE p3 ADD CONSTRAINT p3nn NOT NULL a NO INHERIT",
    ] {
        ok(&mut s, sql);
    }
    for (sql, message) in [
        (
            "INSERT INTO p VALUES (NULL, 1, 1)",
            "null value in column \"a\" of relation \"p\" violates not-null constraint",
        ),
        (
            "ALTER TABLE q ADD CONSTRAINT qx NOT NULL x NO INHERIT",
            "cannot change NO INHERIT status of NOT NULL constraint \"q_x_not_null\" on relation \"q\"",
        ),
        (
            "ALTER TABLE pt ADD CONSTRAINT x NOT NULL a NO INHERIT",
            "not-null constraints on partitioned tables cannot be NO INHERIT",
        ),
        (
            "CREATE TABLE pt2 (a int NOT NULL NO INHERIT) PARTITION BY RANGE (a)",
            "not-null constraints on partitioned tables cannot be NO INHERIT",
        ),
    ] {
        let (_, got, _) = refused(&mut s, sql);
        assert_eq!(got, message, "{sql}");
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(
                s,
                "SELECT conname, connoinherit, pg_get_constraintdef(oid) FROM pg_constraint \
                 WHERE conrelid = 'p'::regclass ORDER BY 1"
            ),
            "bnn|t|NOT NULL b NO INHERIT,p_a_not_null|t|NOT NULL a NO INHERIT,p_c_not_null|f|NOT NULL c"
        );
        assert_eq!(
            one(
                s,
                "SELECT attname, attnotnull FROM pg_attribute \
                 WHERE attrelid = 'ch'::regclass AND attnum > 0 ORDER BY attnum"
            ),
            "a|f,b|f,c|t"
        );
        assert_eq!(
            one(
                s,
                "SELECT c.relname, a.attnotnull, coalesce(n.connoinherit::text, '-') \
                 FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'a' \
                 LEFT JOIN pg_constraint n ON n.conrelid = c.oid AND n.contype = 'n' \
                 WHERE c.relname IN ('p3', 'c3') ORDER BY 1"
            ),
            "c3|f|-,p3|t|true"
        );
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
