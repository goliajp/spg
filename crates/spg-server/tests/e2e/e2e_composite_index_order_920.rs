//! 9.2.0 — an index on a column whose values the B-tree holds no key for
//! (a composite, jsonb, an array, float8, inet, interval) made `ORDER BY`
//! over that column walk the index, and the walk reached only the NULL
//! rows: `SELECT r FROM t ORDER BY r` answered 0 rows with the index and
//! every row without it. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_index_on_a_composite_column_keeps_order_by_whole() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE cpe AS (x int, y text)",
        "CREATE TABLE ixe (r cpe)",
        "INSERT INTO ixe VALUES (ROW(2,'b')), (ROW(1,'a')), (ROW(NULL,'a')), (ROW(1,NULL)), \
         (NULL), (ROW(NULL,NULL)), (ROW(1,'b'))",
        "CREATE INDEX ixe_r ON ixe (r)",
        // rows inserted after the index was built
        "INSERT INTO ixe VALUES (ROW(0,'z')), (ROW(1,'aa')), (ROW(NULL,'b')), (NULL)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(&mut s, "SELECT r FROM ixe ORDER BY r"),
        "(0,z),(1,a),(1,aa),(1,b),(1,),(2,b),(,a),(,b),(,),NULL,NULL"
    );
    assert_eq!(
        one(&mut s, "SELECT r FROM ixe ORDER BY r DESC"),
        "NULL,NULL,(,),(,b),(,a),(2,b),(1,),(1,b),(1,aa),(1,a),(0,z)"
    );
    assert_eq!(
        one(&mut s, "SELECT r FROM ixe ORDER BY r NULLS FIRST"),
        "NULL,NULL,(0,z),(1,a),(1,aa),(1,b),(1,),(2,b),(,a),(,b),(,)"
    );
    assert_eq!(
        one(&mut s, "SELECT r FROM ixe ORDER BY r LIMIT 2"),
        "(0,z),(1,a)"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT r FROM ixe WHERE r > ROW(1,'a')::cpe ORDER BY r"
        ),
        "(1,aa),(1,b),(1,),(2,b),(,a),(,b),(,)"
    );
    assert_eq!(
        one(&mut s, "SELECT r FROM ixe WHERE r = ROW(0,'z')::cpe"),
        "(0,z)"
    );
    // a unique index on a composite column refuses a duplicate, NULL fields
    // included; a NULL row equals no other
    for sql in [
        "CREATE TABLE ue (r cpe)",
        "CREATE UNIQUE INDEX ue_r ON ue (r)",
        "INSERT INTO ue VALUES (ROW(1,'a'))",
        "INSERT INTO ue VALUES (ROW(1,NULL))",
        "INSERT INTO ue VALUES (NULL)",
        "INSERT INTO ue VALUES (NULL)",
        "INSERT INTO ue VALUES (ROW(NULL,NULL))",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "INSERT INTO ue VALUES (ROW(1,'a'))",
        "INSERT INTO ue VALUES (ROW(1,NULL))",
        "INSERT INTO ue VALUES (ROW(NULL,NULL))",
    ] {
        let e = err(&mut s, sql);
        assert!(
            e.contains("duplicate key value violates unique constraint \"ue_r\""),
            "{sql}: {e}"
        );
    }
    assert_eq!(
        one(&mut s, "SELECT r FROM ue ORDER BY r"),
        "(1,a),(1,),(,),NULL,NULL"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_index_on_an_unkeyed_column_type_keeps_order_by_whole() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (ty, values, expected) in [
        (
            "jsonb",
            "('{\"a\":2}'), ('{\"a\":1}'), ('[1]'), ('3')",
            "3,[1],{\"a\": 1},{\"a\": 2}",
        ),
        ("int[]", "('{2}'), ('{1,2}'), ('{1}')", "{1},{1,2},{2}"),
        ("float8", "(2.5), (1.5)", "1.5,2.5"),
        ("inet", "('10.0.0.2'), ('10.0.0.1')", "10.0.0.1,10.0.0.2"),
        ("interval", "('2 days'), ('1 day')", "1 day,2 days"),
    ] {
        ok(&mut s, "DROP TABLE IF EXISTS k");
        ok(&mut s, &format!("CREATE TABLE k (v {ty})"));
        ok(&mut s, &format!("INSERT INTO k VALUES {values}"));
        ok(&mut s, "CREATE INDEX k_v ON k (v)");
        assert_eq!(one(&mut s, "SELECT v FROM k ORDER BY v"), expected, "{ty}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
