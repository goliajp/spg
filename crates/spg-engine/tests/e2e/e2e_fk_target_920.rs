//! 9.2.0 — a foreign key references a unique key that is not deferrable,
//! as PostgreSQL 18.6 requires: the referenced columns, in any order, are
//! a primary key, a unique constraint or a unique index. SPG took any
//! indexed columns, and a deferrable key, which PostgreSQL refuses with
//! 42830 and 55000. MySQL 8.0 references any indexed columns, and so does
//! the MySQL dialect. Expected errors are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_foreign_key_references_an_immediate_unique_key() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE d (a int PRIMARY KEY DEFERRABLE, c int UNIQUE, u int UNIQUE DEFERRABLE, n int, m int)",
        "CREATE INDEX ON d (n)",
        "CREATE UNIQUE INDEX ON d (m)",
        "CREATE TABLE d6 (a int UNIQUE DEFERRABLE, UNIQUE (a))",
        "CREATE TABLE d5 (a int, b int, UNIQUE (a, b), UNIQUE (b) DEFERRABLE)",
        "CREATE TABLE d7 (a int, b int, UNIQUE (b, a))",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for (sql, want) in [
        (
            "CREATE TABLE e (x int REFERENCES d DEFERRABLE)",
            "ERROR:  55000: cannot use a deferrable primary key for referenced table \"d\"",
        ),
        (
            "CREATE TABLE e (x int REFERENCES d (u))",
            "ERROR:  55000: cannot use a deferrable unique constraint for referenced table \"d\"",
        ),
        (
            "CREATE TABLE e (x int REFERENCES d (a))",
            "ERROR:  55000: cannot use a deferrable unique constraint for referenced table \"d\"",
        ),
        (
            "CREATE TABLE e (x int REFERENCES d (n))",
            "ERROR:  42830: there is no unique constraint matching given keys for referenced table \"d\"",
        ),
        (
            "CREATE TABLE s1 (a int PRIMARY KEY DEFERRABLE, b int REFERENCES s1)",
            "ERROR:  55000: cannot use a deferrable primary key for referenced table \"s1\"",
        ),
        (
            "CREATE TABLE s2 (a int UNIQUE DEFERRABLE, b int REFERENCES s2 (a))",
            "ERROR:  55000: cannot use a deferrable unique constraint for referenced table \"s2\"",
        ),
        (
            "CREATE TABLE s3 (a int, b int REFERENCES s3 (a))",
            "ERROR:  42830: there is no unique constraint matching given keys for referenced table \"s3\"",
        ),
        ("CREATE TABLE e3 (x int REFERENCES d (c))", ""),
        (
            "ALTER TABLE e3 ADD FOREIGN KEY (x) REFERENCES d (a)",
            "ERROR:  55000: cannot use a deferrable unique constraint for referenced table \"d\"",
        ),
        (
            "ALTER TABLE e3 ADD FOREIGN KEY (x) REFERENCES d (n)",
            "ERROR:  42830: there is no unique constraint matching given keys for referenced table \"d\"",
        ),
        // a unique index serves, and so does an immediate key beside a deferrable one
        ("ALTER TABLE e3 ADD FOREIGN KEY (x) REFERENCES d (m)", ""),
        ("CREATE TABLE e6 (x int REFERENCES d6 (a))", ""),
        // the columns in any order
        (
            "CREATE TABLE e5 (x int, y int, FOREIGN KEY (y, x) REFERENCES d5 (b, a))",
            "",
        ),
        (
            "CREATE TABLE e7 (x int, y int, FOREIGN KEY (x, y) REFERENCES d7 (a, b))",
            "",
        ),
        (
            "CREATE TABLE s4 (a int UNIQUE, b int REFERENCES s4 (a))",
            "",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn mysql_references_any_indexed_columns() {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    for sql in [
        "CREATE TABLE p (id int, n int, KEY (n))",
        "CREATE TABLE c (x int, FOREIGN KEY (x) REFERENCES p (n))",
        "CREATE TABLE t (id int, p int, KEY (id), FOREIGN KEY (p) REFERENCES t (id))",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
}
