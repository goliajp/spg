//! 9.2.0 — a derived table or CTE whose columns share a name. `SELECT *
//! FROM (SELECT 1, 2) z` answered 1|1: both columns are `?column?` and
//! the rows were read back by name, so `*` took the first twice. A bare
//! or qualified reference to such a name is ambiguous, as on PostgreSQL
//! 18.6, whose answers these are.

use crate::e2e_array_type_oids_v7400::row_description;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn repeated_names_keep_their_columns_apart() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t (x int, y int)");
    ok(&mut s, "INSERT INTO t VALUES (1, 2), (3, 1)");
    for (sql, want) in [
        ("SELECT * FROM (SELECT 1, 2) z", "1|2"),
        (
            "SELECT z.* FROM (SELECT 1 AS a, 2 AS a) z WHERE true",
            "1|2",
        ),
        ("WITH z AS (SELECT 1, 2) SELECT * FROM z", "1|2"),
        (
            "SELECT * FROM (SELECT x AS a, y AS a FROM t) z ORDER BY 2 DESC",
            "1|2,3|1",
        ),
        (
            "SELECT * FROM (SELECT x + 1, y + 1 FROM t) z ORDER BY 1",
            "2|3,4|2",
        ),
        (
            "WITH z AS (SELECT x, y AS x FROM t) SELECT * FROM z ORDER BY 1",
            "1|2,3|1",
        ),
        (
            "SELECT z.* FROM (SELECT x + 1, y + 1 FROM t) z JOIN t ON t.x = 1",
            "2|3,4|2",
        ),
        (
            "SELECT *, row_number() OVER () FROM (SELECT 1, 2) z",
            "1|2|1",
        ),
        ("SELECT count(*) FROM (SELECT 1 AS a, 2 AS a) z", "1"),
        (
            "SELECT * FROM (SELECT x + 1 FROM t) z ORDER BY 1 DESC",
            "4,2",
        ),
        // a sorted subquery is read through another path
        (
            "SELECT * FROM (SELECT x AS a, y AS a FROM t ORDER BY y) z",
            "3|1,1|2",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let names: Vec<String> = row_description(
        &mut s,
        "SELECT * FROM (SELECT x AS a, y AS a FROM t) z, t AS w",
    )
    .into_iter()
    .map(|(n, _)| n)
    .collect();
    assert_eq!(names, ["a", "a", "x", "y"]);
    for (sql, at) in [
        ("SELECT a FROM (SELECT 1 AS a, 2 AS a) z", "a FROM"),
        ("SELECT z.a FROM (SELECT 1 AS a, 2 AS a) z", "z.a"),
        (
            "SELECT 1 FROM (SELECT 1 AS a, 2 AS a) z WHERE a > 0",
            "a > 0",
        ),
        (
            "WITH z AS (SELECT 1 AS a, 2 AS a) SELECT a FROM z",
            "a FROM",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42702"), "{sql}");
        assert_eq!(
            field(&e.body, b'M').as_deref(),
            Some("column reference \"a\" is ambiguous"),
            "{sql}"
        );
        assert_eq!(
            field(&e.body, b'P'),
            Some((sql.find(at).unwrap() + 1).to_string()),
            "{sql}"
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
