//! 9.2.0 — a domain over an enum has no comparison operator in PostgreSQL
//! 18.6 (`dcol < dcol`, `dcol = unknown`, `dcol = col`, in IN and IS
//! DISTINCT FROM too), only DISTINCT, GROUP BY and ORDER BY; SPG compared
//! the labels. And a literal cast to a domain over integer that its base
//! refuses (`'abc'::pos`) is pointed at, where SPG gave no position.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{at, refused};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_enum_domain_has_no_comparison() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE col AS ENUM ('r', 'g')",
        "CREATE DOMAIN dcol AS col",
        "CREATE TABLE dt (a dcol, b dcol)",
        "INSERT INTO dt VALUES ('r', 'g')",
        "CREATE DOMAIN pos AS int CHECK (VALUE > 0)",
    ] {
        ok(&mut s, sql);
    }
    let missing = |d: &str| format!("operator does not exist: {d}");
    for (sql, message, needle) in [
        ("SELECT a < b FROM dt", missing("dcol < dcol"), "<"),
        ("SELECT a = 'r' FROM dt", missing("dcol = unknown"), "="),
        ("SELECT a = 'r'::col FROM dt", missing("dcol = col"), "="),
        ("SELECT a IN ('r') FROM dt", missing("dcol = unknown"), "IN"),
        (
            "SELECT a IS DISTINCT FROM b FROM dt",
            missing("dcol = dcol"),
            "IS",
        ),
        (
            "SELECT a FROM dt WHERE a = b",
            missing("dcol = dcol"),
            "= b",
        ),
        (
            "SELECT 'abc'::pos",
            String::from("invalid input syntax for type integer: \"abc\""),
            "'abc'",
        ),
    ] {
        let (_, got, position) = refused(&mut s, sql);
        assert_eq!(got, message, "{sql}");
        assert_eq!(position, Some(at(sql, needle)), "{sql}");
    }
    // what a domain over an enum still has
    assert_eq!(one(&mut s, "SELECT a::col = b::col FROM dt"), "f");
    assert_eq!(one(&mut s, "SELECT a, count(*) FROM dt GROUP BY a"), "r|1");
    child.kill().unwrap();
    child.wait().unwrap();
}
