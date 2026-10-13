//! 9.2.0 — a `LANGUAGE sql` function's last statement is checked against
//! the type the function returns when the function is made. PostgreSQL
//! 18.6 refuses with 42P13 a final statement that answers no rows, more
//! than one column for a scalar type, or a column no assignment cast takes
//! to that type, an untyped literal and NULL counting as text; SPG made
//! every such function. A domain stands for its base type both ways, and
//! an enum is written to a string type. Expected values are PostgreSQL
//! 18.6's.

use crate::e2e_copy_903::ok;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

const TEXT: &str = "Actual return type is text.";
const ONE: &str = "Final statement must return exactly one column.";
const ROWS: &str =
    "Function's final statement must be SELECT or INSERT/UPDATE/DELETE/MERGE RETURNING.";

#[test]
fn a_sql_function_returns_what_it_declares() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE mood AS ENUM ('a', 'b')",
        "CREATE DOMAIN dm AS mood",
        "CREATE DOMAIN di AS int CHECK (VALUE > 0)",
        "CREATE TYPE pair AS (x int, y text)",
        "CREATE TABLE t (i int, s text, m mood, n numeric, b bigint, dmm dm, dii di, a int[])",
    ] {
        ok(&mut s, sql);
    }
    for (name, returns, body, ty, detail) in [
        ("f1", "mood", "SELECT ''b''", "mood", TEXT),
        ("f2", "int", "SELECT s FROM t", "integer", TEXT),
        ("f6", "mood", "SELECT s FROM t", "mood", TEXT),
        ("f7", "mood", "SELECT ''b''::text", "mood", TEXT),
        ("f8", "int", "SELECT 1, 2", "integer", ONE),
        (
            "f9",
            "int",
            "SELECT i FROM t; SELECT s FROM t",
            "integer",
            TEXT,
        ),
        (
            "f11",
            "int",
            "INSERT INTO t (i) VALUES (1)",
            "integer",
            ROWS,
        ),
        ("f13", "SETOF int", "SELECT s FROM t", "integer", TEXT),
        ("f16", "int", "SELECT NULL", "integer", TEXT),
        (
            "f18",
            "int",
            "SELECT m FROM t",
            "integer",
            "Actual return type is mood.",
        ),
        ("f19", "di", "SELECT s FROM t", "di", TEXT),
    ] {
        let sql = format!("CREATE FUNCTION {name}() RETURNS {returns} LANGUAGE sql AS '{body}'");
        let msgs = query(&mut s, &sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(&sql);
        let want = format!("return type mismatch in function declared to return {ty}");
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42P13"), "{sql}");
        assert_eq!(field(&e.body, b'M'), Some(want), "{sql}");
        assert_eq!(field(&e.body, b'D').as_deref(), Some(detail), "{sql}");
        let context = format!("SQL function \"{name}\"");
        assert_eq!(field(&e.body, b'W'), Some(context), "{sql}");
    }
    for (returns, body) in [
        ("int", "SELECT b FROM t"),
        ("bigint", "SELECT i FROM t"),
        ("text", "SELECT i FROM t"),
        ("numeric", "SELECT i FROM t"),
        ("void", "SELECT s FROM t"),
        ("text", "SELECT $1"),
        ("int", "SELECT 1.5"),
        ("varchar", "SELECT s FROM t"),
        ("dm", "SELECT m FROM t"),
        ("mood", "SELECT dmm FROM t"),
        ("di", "SELECT i FROM t"),
        ("int", "SELECT dii FROM t"),
        ("text", "SELECT m FROM t"),
        ("pair", "SELECT i, s FROM t"),
        ("int", "UPDATE t SET i = 1 RETURNING i"),
        // what describing cannot type is not refused
        ("int", "SELECT unnest(a) FROM t"),
        ("int", "SELECT x FROM (SELECT unnest(a) AS x FROM t) q"),
    ] {
        let sql = format!(
            "CREATE OR REPLACE FUNCTION g(p text) RETURNS {returns} LANGUAGE sql AS '{body}'"
        );
        ok(&mut s, "DROP FUNCTION IF EXISTS g(text)");
        ok(&mut s, &sql);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
