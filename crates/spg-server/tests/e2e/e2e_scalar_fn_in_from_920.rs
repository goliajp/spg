//! 9.2.0 — a function that returns no set stands in FROM as one row, as on
//! PostgreSQL 18.6: its column is named after the item's alias, else the
//! function, and a function with OUT parameters gives one column each.
//! SPG refused every built-in (`table function abs() is not supported in
//! FROM`) and every user function without SETOF, and a correlated call
//! (`FROM t, upper(a::text) AS g`) answered `g` as a one-field record.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_scalar_function_in_from_is_one_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION p1(x int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN x * 2; END $$",
        "CREATE FUNCTION s2(x int) RETURNS text LANGUAGE sql AS 'SELECT x::text || ''!'''",
        "CREATE FUNCTION u8(a int, OUT o int, OUT p text) LANGUAGE plpgsql \
         AS $$ BEGIN o := a + 1; p := 2.5; END $$",
        "CREATE TABLE t (a int)",
        "INSERT INTO t VALUES (1), (2)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT * FROM abs(-3)", "3\n"),
        ("SELECT l FROM lower('AB') AS l", "ab\n"),
        ("SELECT x FROM abs(-7) AS t(x)", "7\n"),
        ("SELECT p1 FROM p1(5)", "10\n"),
        ("SELECT * FROM s2(3) AS v", "3!\n"),
        ("SELECT * FROM u8(1)", "2|2.5\n"),
        ("SELECT p FROM u8(1)", "2.5\n"),
        ("SELECT count(*) FROM upper('x') u JOIN t ON true", "2\n"),
        ("SELECT a, f FROM t, abs(-a) AS f ORDER BY a", "1|1\n2|2\n"),
        (
            "SELECT a, g FROM t CROSS JOIN LATERAL upper(a::text) AS g ORDER BY a",
            "1|1\n2|2\n",
        ),
        (
            "SELECT a, g.g FROM t, upper(a::text) AS g ORDER BY a",
            "1|1\n2|2\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    let msgs = query(&mut s, "SELECT * FROM nosuchfn(1)");
    let e = msgs.iter().find(|m| m.ty == b'E').unwrap();
    assert_eq!(field(&e.body, b'C').as_deref(), Some("42883"));
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some("function nosuchfn(integer) does not exist")
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
