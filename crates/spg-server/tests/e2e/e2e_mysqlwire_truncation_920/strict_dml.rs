use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{
    auth_open_mode, auth_open_mode_with_db, err_of, err_parts, exec_ok, query_rows, spawn,
};

use crate::e2e_mysqlwire_stmt::{
    build_execute_text, read_packet, read_prepare_ok, send_prepare, write_packet,
};

const EMPTY_ROWS: [Vec<Option<String>>; 0] = [];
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
    assert_eq!(query_rows(&mut s, "SHOW WARNINGS"), EMPTY_ROWS);

    errors(&mut s, DATE, "UPDATE t SET d = '2024-02-30' WHERE id = 1");
    assert_eq!(
        query_rows(&mut s, "SELECT @@warning_count, @@error_count"),
        [row(&["1", "1"])]
    );
    assert_eq!(query_rows(&mut s, "SHOW WARNINGS"), EMPTY_ROWS);
    assert_eq!(
        query_rows(&mut s, "SELECT id, n, d FROM t"),
        [row(&["1", "32", "2024-02-29"])]
    );
}

fn execute_text_parameter_error(
    s: &mut TcpStream,
    (code, state, message): (u16, &str, &str),
    sql: &str,
    value: &str,
) {
    send_prepare(s, sql);
    let (id, columns, params) = read_prepare_ok(s);
    assert_eq!((columns, params), (0, 1));
    write_packet(s, 0, &build_execute_text(id, value));
    assert_eq!(
        err_parts(&read_packet(s).1),
        (code, state.into(), message.into())
    );
    error_diagnostics(s, code, message);
}

#[test]
fn strict_binary_assignment_errors_preserve_transaction_rows() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "strict_binary");
    setup(&mut s);

    exec_ok(&mut s, "START TRANSACTION");
    exec_ok(&mut s, "UPDATE t SET n = 31 WHERE id = 1");
    execute_text_parameter_error(&mut s, RANGE, "UPDATE t SET n = ? WHERE id = 1", "300");
    assert_eq!(query_rows(&mut s, "SELECT n FROM t"), [row(&["31"])]);
    exec_ok(&mut s, "ROLLBACK");

    execute_text_parameter_error(
        &mut s,
        DATE,
        "INSERT INTO t VALUES (2, 10, ?)",
        "2024-02-30",
    );
    assert_eq!(query_rows(&mut s, "SELECT n FROM t"), [row(&["32"])]);
    assert_eq!(query_rows(&mut s, "SHOW COUNT(*) WARNINGS"), [row(&["0"])]);
}

#[test]
fn strict_assignment_diagnostics_are_session_local() {
    let (_guard, addr) = spawn();
    let mut a = auth_open_mode(&addr);
    exec_ok(&mut a, "CREATE DATABASE strict_sessions");
    exec_ok(&mut a, "USE strict_sessions");
    setup(&mut a);
    let mut b = auth_open_mode_with_db(&addr, "strict_sessions");

    exec_ok(&mut b, "SET sql_mode = ''");
    exec_ok(&mut b, "INSERT INTO t VALUES (2, 300, '2024-02-29')");
    assert_eq!(
        query_rows(&mut a, "SELECT CAST('5tail' AS SIGNED)"),
        [row(&["5"])]
    );
    assert_eq!(
        query_rows(&mut a, "SHOW WARNINGS"),
        [row(&[
            "Warning",
            "1292",
            "Truncated incorrect INTEGER value: '5tail'"
        ])]
    );

    errors(&mut a, RANGE, "UPDATE t SET n = '300' WHERE id = 1");
    assert_eq!(
        query_rows(&mut b, "SHOW WARNINGS"),
        [row(&["Warning", "1264", RANGE.2])]
    );
    assert_eq!(query_rows(&mut b, "SHOW ERRORS"), EMPTY_ROWS);
    assert_eq!(query_rows(&mut b, "SHOW COUNT(*) WARNINGS"), [row(&["1"])]);
    assert_eq!(query_rows(&mut b, "SHOW COUNT(*) ERRORS"), [row(&["0"])]);
}
