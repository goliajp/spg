//! 9.2.0 — MySQL's `AND` / `OR` leave the right operand unread once the
//! left decides (MySQL 9.7.4): `1 OR last_insert_id(42)` sets nothing, and a
//! string column there warns of nothing. A statement a release before 9.2.0
//! logged replays reading both sides. PostgreSQL's `AND` / `OR` keep their
//! reading: three-valued, a non-boolean operand refused, a run-time error on
//! the right spared only when the left decides.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn cell(v: &Value<'_>) -> String {
    match v {
        Value::Null => "NULL".into(),
        other => spg_engine::eval::value_to_text(other),
    }
}

fn render(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| r.values.iter().map(cell).collect::<Vec<_>>().join(","))
            .collect::<Vec<_>>()
            .join("|"),
        Ok(other) => panic!("{sql}: expected rows, got {other:?}"),
        Err(err) => format!("E:{err}"),
    }
}

#[test]
fn the_pg_dialect_and_or_are_unchanged() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE pa (i int)").unwrap();
    e.execute("INSERT INTO pa VALUES (1), (2)").unwrap();
    let cases = [
        (
            "SELECT NULL AND false, NULL OR true, NULL AND true, true OR NULL",
            "false,true,NULL,true",
        ),
        ("SELECT false AND (1/0 = 1)", "false"),
        (
            "SELECT 1 AND true",
            "E:eval: type mismatch: argument of AND must be type boolean, not type integer",
        ),
        ("SELECT i FROM pa WHERE i > 5 AND (i/0 = 1)", ""),
        (
            "SELECT i FROM pa WHERE i > 1 OR (i/0 = 1) ORDER BY i",
            "E:eval: division by zero",
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(render(&mut e, sql), want, "{sql}");
    }
}

fn my() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    e
}

/// A MySQL client sees a truth value as 1 or 0.
fn myr(e: &mut Engine, sql: &str) -> String {
    render(e, sql).replace("true", "1").replace("false", "0")
}

fn warnings(e: &Engine) -> Vec<String> {
    e.mysql_warnings()
        .iter()
        .map(|w| format!("{}:{}", w.code, w.message))
        .collect()
}

#[test]
fn or_leaves_last_insert_id_unread() {
    let mut e = my();
    for (sql, value, id) in [
        ("SELECT 1 OR last_insert_id(42)", "1", "0"),
        ("SELECT 0 AND last_insert_id(44)", "0", "0"),
        ("SELECT 0 OR last_insert_id(43)", "1", "43"),
    ] {
        assert_eq!(myr(&mut e, sql), value, "{sql}");
        assert_eq!(myr(&mut e, "SELECT last_insert_id()"), id, "{sql}");
    }
}

#[test]
fn a_varchar_column_right_of_a_decided_left_is_unread() {
    let mut e = my();
    e.execute("CREATE TABLE s (k int, vc varchar(16))").unwrap();
    e.execute("INSERT INTO s VALUES (1, 'abc'), (2, '1')")
        .unwrap();
    for (sql, want) in [
        ("SELECT k, 1 OR vc = 1 FROM s ORDER BY k", "1,1|2,1"),
        ("SELECT k, 0 AND vc = 1 FROM s ORDER BY k", "1,0|2,0"),
        ("SELECT k FROM s WHERE k > 0 OR vc = 1 ORDER BY k", "1|2"),
    ] {
        assert_eq!(myr(&mut e, sql), want, "{sql}");
        assert_eq!(warnings(&e), Vec::<String>::new(), "{sql}");
    }
    // a strict write through a view whose condition the left decides
    e.execute("SET sql_mode = 'STRICT_TRANS_TABLES'").unwrap();
    e.execute("CREATE VIEW sv AS SELECT k, vc FROM s WHERE k > 0 OR vc = 1")
        .unwrap();
    e.execute("UPDATE sv SET k = k + 10").unwrap();
    assert_eq!(myr(&mut e, "SELECT k FROM s ORDER BY k"), "11|12");
    e.execute("UPDATE s SET k = k - 10").unwrap();
    e.execute("SET sql_mode = ''").unwrap();
    // the left decides nothing, so the right is read and warns
    let sql = "SELECT k FROM s WHERE k > 1 OR vc = 1 ORDER BY k";
    assert_eq!(myr(&mut e, sql), "2");
    assert_eq!(
        warnings(&e),
        ["1292:Truncated incorrect DOUBLE value: 'abc'"],
        "{sql}"
    );
}

#[test]
fn an_older_release_replay_still_reads_both_sides() {
    let mut e = my();
    e.replay_as_older_release(true);
    assert_eq!(myr(&mut e, "SELECT 1 OR last_insert_id(42)"), "1");
    e.replay_as_older_release(false);
    assert_eq!(myr(&mut e, "SELECT last_insert_id()"), "42");
    assert_eq!(myr(&mut e, "SELECT 1 OR last_insert_id(7)"), "1");
    assert_eq!(myr(&mut e, "SELECT last_insert_id()"), "42");
}

/// MySQL reads a string column compared with a number only on the rows the
/// conjuncts written before it let through, so a cheaper conjunct written
/// after it does not run first.
#[test]
fn a_string_read_as_a_number_keeps_the_written_order() {
    let mut e = my();
    e.execute("CREATE TABLE s (k int, vc varchar(16))").unwrap();
    e.execute("INSERT INTO s VALUES (1, '1'), (2, 'abc')")
        .unwrap();
    let warned = ["1292:Truncated incorrect DOUBLE value: 'abc'"];
    for (sql, want, warns) in [
        ("SELECT k FROM s WHERE k = 1 AND vc > 0", "1", &[][..]),
        ("SELECT k FROM s WHERE k > 1 AND vc > 0", "", &warned[..]),
        ("SELECT k FROM s WHERE vc > 0 AND k > 1", "", &warned[..]),
        ("SELECT k FROM s WHERE vc = 'x' AND k > 1", "", &[][..]),
    ] {
        assert_eq!(myr(&mut e, sql), want, "{sql}");
        assert_eq!(warnings(&e), warns, "{sql}");
    }
}
