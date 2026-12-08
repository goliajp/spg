//! 9.2.0 — a string MySQL reads as a number past its leading number, as
//! MySQL 9.7 answers it under its default strict `sql_mode`: UPDATE,
//! DELETE and INSERT fail with 1292 `Truncated incorrect DOUBLE value`
//! and change nothing; SELECT uses the leading number and warns 1292.
//! SPG changed the rows, and its SELECT refused `varchar_col = 3`
//! outright (`operator does not exist: text = integer`).

use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, err_of, exec_ok, query_rows, query_scalar, spawn,
};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_truncated_number_fails_a_write_and_warns_a_read() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    exec_ok(
        &mut my,
        "CREATE TABLE t (id int PRIMARY KEY, v int, s varchar(10))",
    );
    exec_ok(
        &mut my,
        "INSERT INTO t VALUES (1, 10, 'abc'), (2, 20, '2'), (3, 30, '3x')",
    );
    for (sql, bad) in [
        ("UPDATE t SET v = 0 WHERE 'x' || id = 1", "x"),
        ("UPDATE t SET v = 1 WHERE id = '1x'", "1x"),
        ("UPDATE t SET v = 3 WHERE s = 2", "abc"),
        ("DELETE FROM t WHERE id = 'zz'", "zz"),
        ("UPDATE t SET v = v + '5y' WHERE id = 2", "5y"),
        ("INSERT INTO t VALUES (4, '5y' + 1, 'q')", "5y"),
    ] {
        assert_eq!(
            err_of(&mut my, sql),
            (
                1292,
                "22007".to_string(),
                format!("Truncated incorrect DOUBLE value: '{bad}'")
            ),
            "{sql}"
        );
    }
    // spaces around the number and an empty string are not truncation
    exec_ok(&mut my, "UPDATE t SET v = 5 WHERE id = ' 2'");
    exec_ok(&mut my, "UPDATE t SET v = 6 WHERE id = '2.0 '");
    exec_ok(&mut my, "UPDATE t SET v = 7 WHERE id = ''");
    assert_eq!(
        query_scalar(&mut my, "SELECT GROUP_CONCAT(v ORDER BY id) FROM t"),
        "10,6,30"
    );
    // a read uses the leading number, and says so
    assert_eq!(
        query_scalar(&mut my, "SELECT COUNT(*) FROM t WHERE s = 3"),
        "1"
    );
    let warned = query_rows(&mut my, "SHOW WARNINGS");
    let said: Vec<_> = warned
        .iter()
        .map(|r| (r[1].clone(), r[2].clone()))
        .collect();
    assert_eq!(
        said,
        [
            (
                Some("1292".into()),
                Some("Truncated incorrect DOUBLE value: 'abc'".into())
            ),
            (
                Some("1292".into()),
                Some("Truncated incorrect DOUBLE value: '3x'".into())
            ),
        ]
    );
    assert_eq!(
        query_scalar(
            &mut my,
            "SELECT GROUP_CONCAT(id ORDER BY id) FROM t WHERE s >= 2"
        ),
        "2,3"
    );
    assert_eq!(
        query_scalar(&mut my, "SELECT COUNT(*) FROM t WHERE v = '10x'"),
        "1"
    );
}

/// MySQL reads a number by its text under LIKE, and a number or a string of
/// digits as a date when an INTERVAL is added to it, by its YYYYMMDD /
/// YYMMDD / YYYYMMDDHHMMSS digits: no date makes the sum NULL and warns 1292
/// `Incorrect datetime value`, a fraction is dropped with `Truncated
/// incorrect date value`. SPG refused LIKE on an integer and an INTERVAL
/// added to one, and read `'200101'` as an interval. The answers are MySQL 9.7's.
#[test]
fn a_number_is_text_to_like_and_a_date_to_an_interval() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    exec_ok(
        &mut my,
        "CREATE TABLE t (id int, d decimal(10,1), s varchar(20))",
    );
    exec_ok(
        &mut my,
        "INSERT INTO t VALUES (1, 20200101.5, '200101'), (10, 1.0, '20201301'), \
         (20200101, NULL, '20200101123000')",
    );
    let text = |my: &mut std::net::TcpStream, sql: &str| -> String {
        let rows = query_rows(my, sql);
        let rows = rows.into_iter().map(|r| {
            let cells = r.into_iter().map(|v| v.unwrap_or_else(|| "NULL".into()));
            cells.collect::<Vec<_>>().join("|")
        });
        rows.collect::<Vec<_>>().join(";")
    };
    for (sql, want) in [
        ("SELECT id FROM t WHERE id LIKE '1%' ORDER BY id", "1;10"),
        (
            "SELECT id + INTERVAL 1 DAY FROM t ORDER BY id",
            "NULL;NULL;2020-01-02",
        ),
        (
            "SHOW WARNINGS",
            "Warning|1292|Incorrect datetime value: '1';Warning|1292|Incorrect datetime value: '10'",
        ),
        (
            "SELECT s + INTERVAL 1 DAY FROM t ORDER BY id",
            "2020-01-02;NULL;2020-01-02 12:30:00",
        ),
        (
            "SELECT d + INTERVAL 1 DAY FROM t ORDER BY id",
            "2020-01-02;NULL;NULL",
        ),
        (
            "SHOW WARNINGS",
            "Warning|1292|Truncated incorrect date value: '20200101.5';\
             Warning|1292|Incorrect datetime value: '1.0'",
        ),
        (
            "SELECT INTERVAL 1 DAY + id FROM t ORDER BY id",
            "NULL;NULL;2020-01-02",
        ),
    ] {
        assert_eq!(text(&mut my, sql), want, "{sql}");
    }
}

// A number past DOUBLE's range is its largest, and truncation; SPG read
// `'1e400'` as Infinity without a warning and stored it.
#[test]
fn a_string_past_doubles_range_is_its_largest() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "tr");
    exec_ok(&mut s, "create table t (s varchar(10), d double)");
    exec_ok(&mut s, "insert into t values ('1e400', 1), ('-1e400', 2)");
    let (max, min) = ("1.7976931348623157e308", "-1.7976931348623157e308");
    for (sql, want) in [
        ("select s + 0 from t where d = 1", max),
        ("select s * 1 from t where d = 2", min),
        ("select cast(s as double) from t where d = 2", min),
        ("select sum(s) from t where d = 1", max),
        ("select mod('1e400', 7)", "5"),
    ] {
        assert_eq!(query_scalar(&mut s, sql), want, "{sql}");
        let bad = if want == min { "-1e400" } else { "1e400" };
        let warned = query_rows(&mut s, "show warnings");
        assert_eq!(
            warned[0][2].as_deref(),
            Some(format!("Truncated incorrect DOUBLE value: '{bad}'").as_str()),
            "{sql}"
        );
    }
    let refused = err_of(&mut s, "update t set d = s + 0 where d = 2");
    assert_eq!(
        (refused.0, refused.2.as_str()),
        (1292, "Truncated incorrect DOUBLE value: '-1e400'")
    );
}

#[path = "e2e_mysqlwire_truncation_920/expression_dml.rs"]
mod expression_dml;
mod strict_dml;
