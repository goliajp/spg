//! 9.2.0 — `x.f` reads as `f(x)` where the FROM item `x` has no column `f`
//! and `f` takes it, as on PostgreSQL 18.6: a function of a table's row
//! (`t.full_name`), or of a scalar function item's value (`f.abs`). A SQL
//! function given a row reads its fields (`r.b`). SPG answered `column
//! t.full_name does not exist`, and `missing FROM-clause entry for table
//! "r"` inside the function. A subquery's row is cast to the parameter's
//! row type, which refuses one that does not fit (42846).

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn an_attribute_names_a_function_of_the_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b text)",
        "INSERT INTO t VALUES (-1, 'x'), (2, 'y')",
        "CREATE FUNCTION full_name(r t) RETURNS text LANGUAGE sql AS 'SELECT r.b || r.a'",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT f.abs FROM t, abs(-a) AS f ORDER BY 1", "1\n2\n"),
        ("SELECT t.full_name FROM t ORDER BY 1", "x-1\ny2\n"),
        ("SELECT full_name(t) FROM t ORDER BY 1", "x-1\ny2\n"),
        ("SELECT x.full_name FROM t AS x ORDER BY 1", "x-1\ny2\n"),
        (
            "SELECT t.full_name FROM (SELECT 5 AS a, 'q'::text AS b) AS t",
            "q5\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    let sql = "SELECT t.full_name FROM (SELECT 5 AS a) AS t";
    let msgs = query(&mut s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    assert_eq!(field(&e.body, b'C').as_deref(), Some("42846"));
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some("cannot cast type record to t")
    );
    assert_eq!(
        field(&e.body, b'D').as_deref(),
        Some("Input has too few columns.")
    );
    for (sql, msg) in [
        ("SELECT t.nosuch FROM t", "column t.nosuch does not exist"),
        (
            "SELECT t.upper FROM (SELECT 'ab'::text AS t) s, LATERAL (SELECT s.t) AS t ORDER BY 1",
            "column t.upper does not exist",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42703"), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
