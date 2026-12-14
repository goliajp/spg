//! MySQL takes a row constructor only beside another row: compared with
//! one, `<=>` one, or inside one. As a select item, the operand of IS, NOT,
//! AND, OR, XOR or arithmetic, or as a scalar subquery of two columns, it
//! refuses the statement with 1241 (21000) "Operand should contain 1
//! column(s)", on both protocols. SPG reported `(1,2) IS TRUE` as a syntax
//! error, answered `(1,2) IS NULL`, `NOT (1,2)` and `SELECT (1,2)`, and
//! stopped the connection on a prepared `(1,2) XOR 0`. An UPDATE's SET
//! and WHERE and a DELETE's WHERE are refused the same way, before a row
//! changes; SPG ran `DELETE FROM t WHERE (i,1)` and deleted every row.

use super::both::{Answer, prepared, rows, text};
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

#[test]
fn mysql_refuses_a_row_where_one_value_is_wanted() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "row_operand");
    exec_ok(&mut s, "CREATE TABLE t (i int, c varchar(9))");
    exec_ok(&mut s, "INSERT INTO t VALUES (1, 'abc'), (2, 'x')");
    // measured on MySQL 9.7.4, both protocols
    let refused = [
        "SELECT (1,2) IS UNKNOWN",
        "SELECT (1,2) IS NOT UNKNOWN",
        "SELECT (1,2) IS TRUE",
        "SELECT (1,2) IS NOT TRUE",
        "SELECT (1,2) IS FALSE",
        "SELECT (1,2) IS NOT FALSE",
        "SELECT (1,2) IS NULL",
        "SELECT (1,2) IS NOT NULL",
        "SELECT NOT (1,2)",
        "SELECT (1,2) AND 1",
        "SELECT (1,2) OR 0",
        "SELECT (1,2) XOR 0",
        "SELECT ROW(1,2) IS TRUE",
        "SELECT ((1,2)) IS UNKNOWN",
        "SELECT (1,2)",
        "SELECT ROW(1,2)",
        "SELECT (1,2) + 1",
        "SELECT NULL <=> (1,2)",
        "SELECT 1 IN ((1,2))",
        "SELECT (SELECT 1,2) IS UNKNOWN",
        "SELECT (SELECT 1,2)",
        "SELECT i FROM t WHERE (i,1) IS TRUE",
        "SELECT i FROM t WHERE (i,1)",
        "SELECT (i, c) IS NOT NULL FROM t",
    ];
    let error = || {
        let msg = "Operand should contain 1 column(s)".to_owned();
        Answer::Error(1241, "21000".to_owned(), msg)
    };
    for sql in refused {
        assert_eq!(text(&mut s, sql), error(), "{sql}");
        assert_eq!(prepared(&mut s, sql), error(), "{sql} (prepared)");
    }
    let taken = [
        ("SELECT (1,2) <=> (1,2)", "1"),
        ("SELECT ROW(1,2) <=> ROW(1,2)", "1"),
        ("SELECT (1,2) <=> ROW(1,3)", "0"),
        ("SELECT (1,2) = (1,2) IS TRUE", "1"),
        ("SELECT ((1,2) <=> (1,2)) + 1", "2"),
        ("SELECT 1 FROM t WHERE (i, (1,2)) = (1, (1,2))", "1"),
        ("SELECT 1 FROM t WHERE ((i,1)) = ((1,1))", "1"),
        ("SELECT i FROM t WHERE (i, c) = (SELECT 1, 'abc')", "1"),
        (
            "SELECT i FROM t WHERE (i, c) IN ((1, 'abc'), (3, 'z'))",
            "1",
        ),
    ];
    for (sql, want) in taken {
        assert_eq!(text(&mut s, sql), Answer::Text(rows(&[want])), "{sql}");
        assert!(
            matches!(prepared(&mut s, sql), Answer::Binary(r) if r.len() == 1),
            "{sql} (prepared)"
        );
    }
}

#[test]
fn mysql_refuses_a_row_where_one_value_is_wanted_in_update_and_delete() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "row_operand_write");
    exec_ok(&mut s, "CREATE TABLE t (i int, c varchar(9))");
    exec_ok(&mut s, "INSERT INTO t VALUES (1, 'abc'), (2, 'x')");
    // measured on MySQL 9.7.4, both protocols, refused at prepare; SPG refuses
    // the two-column scalar subqueries only at execute
    let refused = [
        "UPDATE t SET i = (i,1) XOR 0",
        "UPDATE t SET i = (i,1)",
        "UPDATE t SET i = ROW(i,1) + 1",
        "UPDATE t SET i = (SELECT 1,2)",
        "UPDATE t SET i = 5 WHERE NOT (i,1)",
        "UPDATE t SET i = 5 WHERE (i,1)",
        "UPDATE t SET i = 5 WHERE (i,1) AND 1",
        "UPDATE t SET i = 5 WHERE i IN (SELECT (1,2))",
        "UPDATE t SET i = 5 WHERE (i,1) IS NULL",
        "DELETE FROM t WHERE NOT (i,1)",
        "DELETE FROM t WHERE (i,1)",
        "DELETE FROM t WHERE (i,1) OR 0",
        "DELETE FROM t WHERE i = (SELECT 1,2)",
        "DELETE FROM t WHERE (i, c) IS NOT NULL",
    ];
    let error = || {
        let msg = "Operand should contain 1 column(s)".to_owned();
        Answer::Error(1241, "21000".to_owned(), msg)
    };
    for sql in refused {
        assert_eq!(text(&mut s, sql), error(), "{sql}");
        assert_eq!(prepared(&mut s, sql), error(), "{sql} (prepared)");
    }
    let all = "SELECT i, c FROM t ORDER BY i";
    assert_eq!(query_rows(&mut s, all), rows(&["1|abc", "2|x"]));
    for sql in [
        "UPDATE t SET c = 'y' WHERE (i, c) = (2, 'x')",
        "UPDATE t SET c = 'z' WHERE (i, c) IN ((1, 'abc'), (3, 'q'))",
        "DELETE FROM t WHERE (i, 1) <=> (2, 1)",
        "UPDATE t SET i = ((i, 1) = (1, 1)) + 10",
    ] {
        exec_ok(&mut s, sql);
    }
    assert_eq!(query_rows(&mut s, all), rows(&["11|z"]));
}
