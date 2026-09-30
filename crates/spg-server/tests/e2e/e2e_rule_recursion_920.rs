//! 9.2.0 — rules that rewrite a statement into itself are refused up front.
//!
//! PostgreSQL's rewriter follows each rule's commands and refuses a table
//! it reaches again: `42P17 infinite recursion detected in rules for
//! relation "a"`, before anything runs and whatever the data. SPG ran the
//! commands and stopped at a depth cap, in the words of a trigger cycle.
//! Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn rules_that_rewrite_a_statement_into_itself_are_refused() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE a (id int)",
        "CREATE TABLE b (id int)",
        "CREATE RULE rab AS ON INSERT TO a DO INSTEAD INSERT INTO b VALUES (NEW.id)",
        "CREATE RULE rba AS ON INSERT TO b DO INSTEAD INSERT INTO a VALUES (NEW.id)",
        "CREATE TABLE c (id int)",
        "CREATE RULE rcc AS ON INSERT TO c DO ALSO INSERT INTO c VALUES (NEW.id + 1)",
        "CREATE TABLE d (id int)",
        "CREATE RULE rdd AS ON UPDATE TO d DO INSTEAD UPDATE d SET id = NEW.id",
        "CREATE TABLE e (id int)",
        "CREATE RULE ree AS ON DELETE TO e DO INSTEAD DELETE FROM e WHERE id = OLD.id",
    ] {
        ok(&mut s, sql);
    }
    for (sql, relation) in [
        ("INSERT INTO a VALUES (1)", "a"),
        ("INSERT INTO c VALUES (1)", "c"),
        ("UPDATE d SET id = 2", "d"),
        ("DELETE FROM e", "e"),
    ] {
        assert_eq!(
            err(&mut s, sql),
            format!("42P17 infinite recursion detected in rules for relation \"{relation}\""),
            "{sql}"
        );
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT (SELECT count(*) FROM a) + (SELECT count(*) FROM b) + (SELECT count(*) FROM c)"
        ),
        "0"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
