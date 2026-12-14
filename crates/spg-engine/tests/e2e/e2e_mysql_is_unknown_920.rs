//! 9.2.0 — MySQL's `x IS [NOT] UNKNOWN` takes an operand of any type and
//! only asks whether it is NULL: it reads no number from it, so `'abc' IS
//! UNKNOWN` is 0 with no warning. SPG refused every non-boolean operand with
//! PostgreSQL's `argument of IS UNKNOWN must be type boolean`, which a
//! PostgreSQL session still answers.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn my() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    e.execute(
        "CREATE TABLE t (vb varbinary(9), tx text, bl blob, e enum('a','b'), st set('x','y'), \
         d date, tm time, y year, j json, n int)",
    )
    .unwrap();
    e.execute(
        "INSERT INTO t VALUES ('abc', 'abc', 'abc', 'b', 'x,y', '2024-01-02', '10:11:12', \
         2024, '{\"a\":1}', NULL)",
    )
    .unwrap();
    e
}

fn truth(e: &mut Engine, sql: &str) -> bool {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => match &rows[0].values[0] {
            Value::Bool(v) => *v,
            other => panic!("`{sql}` not bool: {other:?}"),
        },
        other => panic!("`{sql}`: {other:?}"),
    }
}

#[test]
fn mysql_is_unknown_takes_any_type() {
    let mut e = my();
    // measured on MySQL 9.7.4, both protocols: only NULL is unknown, and nothing warns
    let operands = [
        ("1", false),
        ("0", false),
        ("2.5", false),
        ("0e0", false),
        ("'abc'", false),
        ("'1x'", false),
        ("x'61'", false),
        ("0x0102030405060708090a0b", false),
        ("NULL", true),
        ("vb", false),
        ("tx", false),
        ("bl", false),
        ("e", false),
        ("st", false),
        ("d", false),
        ("tm", false),
        ("y", false),
        ("j", false),
        ("n", true),
    ];
    for (operand, unknown) in operands {
        let sql = format!("SELECT {operand} IS UNKNOWN FROM t");
        assert_eq!(truth(&mut e, &sql), unknown, "{sql}");
        assert!(
            e.mysql_warnings().is_empty(),
            "{sql}: {:?}",
            e.mysql_warnings()
        );
        let sql = format!("SELECT {operand} IS NOT UNKNOWN FROM t");
        assert_eq!(truth(&mut e, &sql), !unknown, "{sql}");
        assert!(
            e.mysql_warnings().is_empty(),
            "{sql}: {:?}",
            e.mysql_warnings()
        );
    }
}

#[test]
fn mysql_is_unknown_filters_a_binary_string_column_without_warning() {
    let mut e = my();
    match e
        .execute("SELECT 'hit' FROM t WHERE vb IS NOT UNKNOWN")
        .unwrap()
    {
        QueryResult::Rows { rows, .. } => assert_eq!(rows.len(), 1),
        other => panic!("{other:?}"),
    }
    assert!(e.mysql_warnings().is_empty(), "{:?}", e.mysql_warnings());
}

#[test]
fn postgres_is_unknown_still_wants_a_boolean() {
    let mut e = Engine::new();
    for (sql, word) in [
        ("SELECT 1 IS UNKNOWN", "IS UNKNOWN"),
        ("SELECT 'abc'::text IS NOT UNKNOWN", "IS NOT UNKNOWN"),
    ] {
        let err = e.execute(sql).unwrap_err().to_string();
        assert!(
            err.contains(&format!("argument of {word} must be type boolean")),
            "{sql}: {err}"
        );
    }
    assert!(truth(&mut e, "SELECT NULL::bool IS UNKNOWN"));
}
