//! 9.2.0 — an error about a relation's rows, columns or constraints names
//! the relation without its schema, as PostgreSQL's do.
//!
//! For a table in another schema SPG wrote `relation "s.t"` where
//! PostgreSQL writes `relation "t"`: in the not-null, check, duplicate-name,
//! column and view refusals. Some of them also differed in kind:
//! `TRUNCATE` of a view answered that the relation does not exist, and a
//! sequence whose MINVALUE was not below its MAXVALUE was made. Expected
//! values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn errors_name_a_relation_without_its_schema() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.t (id int PRIMARY KEY, v int NOT NULL CHECK (v > 0))",
        "INSERT INTO s.t VALUES (1, 1)",
        "CREATE VIEW s.vv AS SELECT 1 AS a",
        "CREATE TABLE s.c (tid int REFERENCES s.t (id))",
        "CREATE TABLE s.t2 (a int)",
        "CREATE SEQUENCE s.q2",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "INSERT INTO s.t VALUES (2, NULL)",
            "23502 null value in column \"v\" of relation \"t\" violates not-null constraint",
        ),
        (
            "INSERT INTO s.t VALUES (3, -1)",
            "23514 new row for relation \"t\" violates check constraint \"t_v_check\"",
        ),
        (
            "CREATE TABLE s.t (x int)",
            "42P07 relation \"t\" already exists",
        ),
        (
            "ALTER TABLE s.t2 RENAME TO t",
            "42P07 relation \"t\" already exists",
        ),
        (
            "ALTER TABLE s.t ADD COLUMN v int",
            "42701 column \"v\" of relation \"t\" already exists",
        ),
        (
            "ALTER TABLE s.t DROP COLUMN nosuch",
            "42703 column \"nosuch\" of relation \"t\" does not exist",
        ),
        (
            "SELECT t.nosuch FROM s.t",
            "42703 column t.nosuch does not exist",
        ),
        ("TRUNCATE s.vv", "42809 \"vv\" is not a table"),
        ("TRUNCATE s.q2", "42809 \"q2\" is not a table"),
        (
            "CREATE SEQUENCE s.q MAXVALUE 1",
            "22023 MINVALUE (1) must be less than MAXVALUE (1)",
        ),
        (
            "ALTER SEQUENCE s.q2 MINVALUE 5 MAXVALUE 3",
            "22023 MINVALUE (5) must be less than MAXVALUE (3)",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        err_detail(&mut s, "INSERT INTO s.vv VALUES (2)"),
        (
            String::from("55000 cannot insert into view \"vv\""),
            String::from(
                "Views that do not select from a single table or view are not automatically updatable."
            )
        )
    );
    assert_eq!(
        err_detail(&mut s, "TRUNCATE s.t"),
        (
            String::from("0A000 cannot truncate a table referenced in a foreign key constraint"),
            String::from("Table \"c\" references \"t\".")
        )
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
