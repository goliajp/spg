//! 9.2.0 — where PostgreSQL 18.6 points for three refusals around composite
//! types: a FROM item named only as a qualifier (`(c).*, c.*` at `c.*`, not
//! at the column `c`), a bad field inside an array literal of a composite
//! type (`'{"(x,y)"}'`, at the literal), and an attribute's type that does
//! not exist (`ADD ATTRIBUTE e mood`, at `mood`). SPG pointed at the column,
//! or nowhere.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{at, refused};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn composite_refusals_are_pointed_where_postgresql_points() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE p AS (a int, b text)",
        "CREATE TABLE w (id int, c p, d p[])",
        "CREATE TYPE ty AS (a int)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, message, needle) in [
        (
            "SELECT (c).*, c.* FROM w",
            "missing FROM-clause entry for table \"c\"",
            "c.*",
        ),
        (
            "INSERT INTO w (id, d) VALUES (1, '{\"(x,y)\"}')",
            "invalid input syntax for type integer: \"x\"",
            "'{",
        ),
        (
            "ALTER TYPE ty ADD ATTRIBUTE e mood",
            "type \"mood\" does not exist",
            "mood",
        ),
        (
            "ALTER TYPE ty ALTER ATTRIBUTE a TYPE mood",
            "type \"mood\" does not exist",
            "mood",
        ),
    ] {
        let (_, got, position) = refused(&mut s, sql);
        assert_eq!(got, message, "{sql}");
        assert_eq!(position, Some(at(sql, needle)), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
