//! 9.2.0 — two refusals PostgreSQL makes from an expression's declared
//! types, before a row is read. A `COLLATE` on a type that takes no
//! collation is 42804, and `1 COLLATE "C"` in an ORDER BY is that
//! expression, not a position; `||` between `"char"` and another string
//! type is ambiguous (42725), naming `name` and `unknown` operands as
//! such. SPG ordered by the position, answered `1`, raised only per row
//! (so not over an empty table) and called a `name` operand `text`.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

/// `CODE message @position | hint` of the error a statement raises.
fn refusal(s: &mut TcpStream, sql: &str) -> String {
    let msgs = query(s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    let get = |c| field(&e.body, c).unwrap_or_default();
    format!("{} {} @{} | {}", get(b'C'), get(b'M'), get(b'P'), get(b'H'))
}

const HINT: &str =
    "Could not choose a best candidate operator. You might need to add explicit type casts.";

#[test]
fn a_type_refuses_what_its_operands_cannot_take() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE n (v name, t text)");
    ok(
        &mut s,
        "INSERT INTO n VALUES ('b', 'b'), ('B', 'B'), ('a', 'a')",
    );
    for (sql, want) in [
        (
            "SELECT t FROM n ORDER BY 1 COLLATE \"C\"",
            "42804 collations are not supported by type integer @28 | ".to_string(),
        ),
        (
            "SELECT t FROM n ORDER BY 2 COLLATE \"C\"",
            "42804 collations are not supported by type integer @28 | ".to_string(),
        ),
        (
            "SELECT 1 COLLATE \"C\"",
            "42804 collations are not supported by type integer @10 | ".to_string(),
        ),
        (
            "SELECT 1.5 COLLATE \"C\" FROM n WHERE false",
            "42804 collations are not supported by type numeric @12 | ".to_string(),
        ),
        (
            "SELECT v || 'r'::\"char\" FROM n WHERE false",
            format!("42725 operator is not unique: name || \"char\" @10 | {HINT}"),
        ),
        (
            "SELECT 'x' || 'r'::\"char\"",
            format!("42725 operator is not unique: unknown || \"char\" @12 | {HINT}"),
        ),
    ] {
        assert_eq!(refusal(&mut s, sql), want, "{sql}");
    }
    // still answered: a string under COLLATE, "char" beside a number
    assert_eq!(
        one(&mut s, "SELECT t FROM n ORDER BY t COLLATE \"C\""),
        "B,a,b"
    );
    assert_eq!(one(&mut s, "SELECT 'r'::\"char\" || 1"), "r1");
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn collation_refusal_names_the_composite_column_type() {
    let (child, mut s) = start(&unique_dir());
    let _child = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TYPE cp AS (x int, y text)");
    ok(&mut s, "CREATE TABLE p (r cp, j jsonb, s text)");
    for (sql, type_name) in [
        ("SELECT s FROM p ORDER BY r COLLATE \"C\"", "cp"),
        ("SELECT q.s FROM p q ORDER BY q.r COLLATE \"C\"", "cp"),
        ("SELECT s FROM p ORDER BY j COLLATE \"C\"", "jsonb"),
    ] {
        let position = sql.find("COLLATE").unwrap() + 1;
        assert_eq!(
            refusal(&mut s, sql),
            format!("42804 collations are not supported by type {type_name} @{position} | ")
        );
    }
    assert_eq!(
        ok(&mut s, "SELECT s FROM p ORDER BY s COLLATE \"C\""),
        Vec::<String>::new()
    );
}
