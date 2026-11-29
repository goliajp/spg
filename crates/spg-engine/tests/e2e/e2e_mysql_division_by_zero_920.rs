//! 9.2.0 — a MySQL division or modulo by zero answers as MySQL 9.7 does:
//! NULL, with warning 1365 `Division by 0` when `sql_mode` has
//! `ERROR_FOR_DIVISION_BY_ZERO` (the default) and the dividend is not NULL,
//! except in an INSERT or UPDATE under that mode and a strict one, where
//! it is error 1365 (an INSERT … SELECT's SELECT included); INSERT IGNORE
//! answers NULL and warns. SPG answered NULL everywhere and warned nowhere,
//! so a strict INSERT … SELECT stored NULL where MySQL refuses it, while
//! VALUES and UPDATE raised PostgreSQL's error whatever the mode.

use spg_engine::{Engine, EngineError, QueryResult};

fn my() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    e.execute("CREATE TABLE d (id int PRIMARY KEY, v int)")
        .unwrap();
    e.execute("INSERT INTO d VALUES (1, 10)").unwrap();
    e
}

fn warnings(e: &Engine) -> usize {
    (e.mysql_warnings().iter())
        .filter(|w| w.code == 1365 && w.message == "Division by 0")
        .count()
}

fn refused(r: Result<QueryResult, EngineError>) -> bool {
    matches!(r, Err(e) if e.to_string().contains("Division by 0"))
}

fn cell(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_read_answers_null_and_warns_unless_the_dividend_is_null() {
    let mut e = my();
    for (sql, warned) in [
        ("SELECT 5 DIV 0", 1),
        ("SELECT MOD(5, 0)", 1),
        ("SELECT 1.5 / 0", 1),
        ("SELECT 2.50 / 0", 1),
        ("SELECT 0 / 0", 1),
        ("SELECT 5 % 0", 1),
        ("SELECT NULL / 0", 0),
        ("SELECT NULL % 0", 0),
        ("SELECT MOD(NULL, 0)", 0),
        ("SELECT 1 / 0, 2 / 0", 2),
    ] {
        assert_eq!(cell(&mut e, sql), "NULL", "{sql}");
        assert_eq!(warnings(&e), warned, "{sql}");
    }
}

#[test]
fn a_strict_write_refuses_it() {
    let mut e = my();
    for sql in [
        "INSERT INTO d VALUES (2, 1/0)",
        "INSERT INTO d SELECT 3, 1/0",
        "INSERT INTO d SELECT 4, 5 DIV 0",
        "INSERT INTO d SELECT 5, MOD(5, 0)",
        "UPDATE d SET v = v / 0 WHERE id = 1",
        "UPDATE d SET v = 7 WHERE 1/0 IS NULL AND id = 1",
    ] {
        assert!(refused(e.execute(sql)), "{sql}");
    }
    e.execute("INSERT IGNORE INTO d SELECT 6, 1/0").unwrap();
    assert_eq!(warnings(&e), 1);
    assert_eq!(
        cell(
            &mut e,
            "SELECT GROUP_CONCAT(id, ':', IFNULL(v, 'n') ORDER BY id) FROM d"
        ),
        "1:10,6:n"
    );
}

#[test]
fn a_loose_mode_stores_null() {
    // strict without ERROR_FOR_DIVISION_BY_ZERO: NULL, no warning
    let mut e = my();
    e.execute("SET sql_mode = 'STRICT_TRANS_TABLES'").unwrap();
    e.execute("INSERT INTO d SELECT 2, 1/0").unwrap();
    assert_eq!(warnings(&e), 0);
    // ERROR_FOR_DIVISION_BY_ZERO without a strict mode: NULL, a warning
    e.execute("SET sql_mode = 'ERROR_FOR_DIVISION_BY_ZERO'")
        .unwrap();
    e.execute("INSERT INTO d SELECT 3, 1/0").unwrap();
    assert_eq!(warnings(&e), 1);
    // neither
    e.execute("SET sql_mode = ''").unwrap();
    e.execute("UPDATE d SET v = 1/0 WHERE id = 1").unwrap();
    assert_eq!(warnings(&e), 0);
    assert_eq!(
        cell(
            &mut e,
            "SELECT GROUP_CONCAT(id, ':', IFNULL(v, 'n') ORDER BY id) FROM d"
        ),
        "1:n,2:n,3:n"
    );
}
