use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_rows, spawn};

const RANGE: (u16, &str, &str) = (1264, "22003", "Out of range value for column 'n' at row 1");
const DATE: (u16, &str, &str) = (
    1292,
    "22007",
    "Incorrect date value: '2024-02-30' for column 'd' at row 1",
);

fn setup(s: &mut TcpStream) {
    exec_ok(s, "CREATE TABLE t (id INT PRIMARY KEY, n TINYINT, d DATE)");
    exec_ok(s, "INSERT INTO t VALUES (1, 32, '2024-02-29')");
    exec_ok(s, "SET sql_mode = 'STRICT_ALL_TABLES'");
}

fn row(values: &[&str]) -> Vec<Option<String>> {
    values.iter().map(|&v| Some(v.into())).collect()
}

fn errors(s: &mut TcpStream, (code, state, message): (u16, &str, &str), sql: &str) {
    assert_eq!(err_of(s, sql), (code, state.into(), message.into()));
    error_diagnostics(s, code, message);
}

fn error_diagnostics(s: &mut TcpStream, code: u16, message: &str) {
    let expected = [row(&["Error", &code.to_string(), message])];
    assert_eq!(query_rows(s, "SHOW WARNINGS"), expected);
    assert_eq!(query_rows(s, "SHOW ERRORS"), expected);
    assert_eq!(query_rows(s, "SHOW COUNT(*) WARNINGS"), [row(&["1"])]);
    assert_eq!(query_rows(s, "SHOW COUNT(*) ERRORS"), [row(&["1"])]);
    assert_eq!(query_rows(s, "SHOW WARNINGS"), expected);
}

#[test]
fn strict_text_assignment_errors_are_readable_and_replaced() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "strict_text");
    setup(&mut s);

    errors(
        &mut s,
        RANGE,
        "INSERT INTO t VALUES (2, '300', '2024-02-29')",
    );
    assert_eq!(query_rows(&mut s, "SELECT 1"), [row(&["1"])]);
    assert!(query_rows(&mut s, "SHOW WARNINGS").is_empty());

    errors(&mut s, DATE, "UPDATE t SET d = '2024-02-30' WHERE id = 1");
    assert_eq!(
        query_rows(&mut s, "SELECT @@warning_count, @@error_count"),
        [row(&["1", "1"])]
    );
    assert!(query_rows(&mut s, "SHOW WARNINGS").is_empty());
    assert_eq!(
        query_rows(&mut s, "SELECT id, n, d FROM t"),
        [row(&["1", "32", "2024-02-29"])]
    );
}
