use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_rows, spawn};
const DATE_ERROR: &str = "Incorrect date value: '2024-02-30' for column 'd' at row 1";
const CAST_WARNING: &str = "Cast to unsigned converted negative integer to its positive complement";
const EMPTY: [Vec<Option<String>>; 0] = [];

fn setup(s: &mut TcpStream) {
    exec_ok(s, "SET sql_mode = 'STRICT_ALL_TABLES'");
    exec_ok(s, "CREATE TABLE t (n BIGINT UNSIGNED, d DATE)");
}

fn row(values: &[&str]) -> Vec<Option<String>> {
    values.iter().map(|&v| Some(v.into())).collect()
}

fn assert_date_error(error: (u16, String, String)) {
    assert_eq!(error, (1292, "22007".into(), DATE_ERROR.into()));
}

fn assert_failed_insert(s: &mut TcpStream, preceding: &[Vec<Option<String>>]) {
    let error = row(&["Error", "1292", DATE_ERROR]);
    let mut expected = preceding.to_vec();
    expected.push(error.clone());
    assert_eq!(query_rows(s, "SHOW WARNINGS"), expected);
    assert_eq!(query_rows(s, "SHOW ERRORS"), [error]);
    assert_eq!(
        query_rows(s, "SHOW COUNT(*) WARNINGS"),
        [row(&[&expected.len().to_string()])]
    );
    assert_eq!(query_rows(s, "SHOW COUNT(*) ERRORS"), [row(&["1"])]);
    assert_eq!(query_rows(s, "SHOW WARNINGS"), expected);
}

fn assert_only_valid_row(s: &mut TcpStream) {
    assert_eq!(
        query_rows(s, "SELECT n, d FROM t"),
        [row(&["18446744073709551615", "2024-02-29"])]
    );
    assert_eq!(query_rows(s, "SHOW WARNINGS"), EMPTY);
}

#[test]
fn strict_insert_keeps_warning_before_date_assignment_error() {
    let (_guard, addr) = spawn();
    let mut a = auth_open_mode_with_db(&addr, "expression_diagnostics");
    setup(&mut a);
    let mut b = auth_open_mode_with_db(&addr, "expression_diagnostics");
    let warning = [row(&["Warning", "1105", CAST_WARNING])];

    exec_ok(
        &mut a,
        "INSERT INTO t VALUES (CAST('-1' AS UNSIGNED), '2024-02-29')",
    );
    assert_eq!(query_rows(&mut a, "SHOW WARNINGS"), warning);
    assert_eq!(query_rows(&mut a, "SHOW ERRORS"), EMPTY);

    let seed = "SELECT CAST('2tail' AS UNSIGNED)";
    for s in [&mut a, &mut b] {
        assert_eq!(query_rows(s, seed), [row(&["2"])]);
        assert_eq!(query_rows(s, "SHOW COUNT(*) WARNINGS"), [row(&["1"])]);
    }
    assert_date_error(err_of(
        &mut a,
        "INSERT INTO t VALUES (CAST('-1' AS UNSIGNED), '2024-02-30')",
    ));
    assert_failed_insert(&mut a, &warning);
    assert_eq!(
        query_rows(&mut b, "SHOW WARNINGS"),
        [row(&[
            "Warning",
            "1292",
            "Truncated incorrect INTEGER value: '2tail'"
        ])]
    );
    assert_eq!(query_rows(&mut b, "SHOW ERRORS"), EMPTY);
    assert_only_valid_row(&mut a);
}
