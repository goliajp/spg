//! 9.2.0 — a string MySQL reads as a number past its leading number, as
//! MySQL 9.7 answers it under its default strict `sql_mode`: UPDATE,
//! DELETE and INSERT fail with 1292 `Truncated incorrect DOUBLE value`
//! and change nothing; SELECT uses the leading number and warns 1292.
//! SPG changed the rows, and its SELECT refused `varchar_col = 3`
//! outright (`operator does not exist: text = integer`).

use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, err_of, exec_ok, query_rows, query_scalar,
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
