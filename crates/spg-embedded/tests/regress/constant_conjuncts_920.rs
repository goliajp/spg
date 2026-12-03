//! 9.2.0 — `x AND false` and `x OR true` are answered without evaluating
//! `x`, as PostgreSQL's planner simplifies them: `WHERE a / b > 0 AND
//! false` divided by zero on a row with `b = 0`. A non-boolean operand is
//! still refused, and a constant that raises still raises. Expected values
//! are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

fn count(db: &mut Database, sql: &str) -> Value<'static> {
    db.query(sql).unwrap_or_else(|e| panic!("{sql}: {e}"))[0][0].clone()
}

#[test]
fn a_constant_conjunct_decides_without_the_other_side() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE r5 (a int, b int)").unwrap();
    db.execute("INSERT INTO r5 VALUES (1, 0), (2, 1)").unwrap();
    for (sql, want) in [
        ("SELECT count(*) FROM r5 WHERE a / b > 0 AND false", 0),
        ("SELECT count(*) FROM r5 WHERE false AND a / b > 0", 0),
        ("SELECT count(*) FROM r5 WHERE a / b > 0 OR true", 2),
        ("SELECT count(*) FROM r5 WHERE a / b > 0 AND 1 = 0", 0),
        (
            "SELECT count(*) FROM r5 WHERE (a / b > 0 AND false) OR a = 2",
            1,
        ),
        ("SELECT count(*) FROM r5 WHERE NOT (a / b > 0 OR true)", 0),
        ("SELECT count(*) FROM r5 WHERE a / b > 0 AND NULL", 0),
        (
            "SELECT count(*) FROM r5 x JOIN r5 y ON x.a / x.b > 0 AND false",
            0,
        ),
    ] {
        assert_eq!(count(&mut db, sql), Value::BigInt(want), "{sql}");
    }
    db.execute("DELETE FROM r5 WHERE false AND a / b > 0")
        .unwrap();
    for (sql, want) in [
        (
            "SELECT count(*) FROM r5 WHERE 5 AND false",
            "argument of AND must be type boolean, not type integer",
        ),
        (
            "SELECT count(*) FROM r5 WHERE a AND false",
            "argument of AND must be type boolean, not type integer",
        ),
        (
            "SELECT count(*) FROM r5 WHERE 1/0 = 1 AND false",
            "division by zero",
        ),
    ] {
        let err = db.query(sql).unwrap_err().to_string();
        assert!(err.contains(want), "{sql}: {err}");
    }
}

/// The same in a select list, named as before; a view keeps the written
/// expression, which PostgreSQL folds only when it plans.
#[test]
fn a_constant_select_item_decides_and_a_view_keeps_its_text() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE r5 (a int, b int)").unwrap();
    db.execute("INSERT INTO r5 VALUES (1, 0), (2, 1)").unwrap();
    let rows = db
        .query("SELECT a / b > 0 AND false, a / b > 0 OR true AS t FROM r5 ORDER BY a")
        .unwrap();
    assert_eq!(rows.len(), 2);
    for r in &rows {
        assert_eq!(r[..], [Value::Bool(false), Value::Bool(true)]);
    }
    db.execute("CREATE VIEW vv AS SELECT a / b > 0 AND false FROM r5")
        .unwrap();
    let def = db.query("SELECT pg_get_viewdef('vv')").unwrap()[0][0].clone();
    let Value::Text(def) = def else {
        panic!("{def:?}")
    };
    assert!(
        def.contains("(((a / b) > 0) AND false) AS \"?column?\""),
        "{def}"
    );
}
