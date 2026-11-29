//! 9.2.0 — MySQL's `UPDATE IGNORE` and `DELETE IGNORE`, as MySQL 9.7
//! answers them: a row that would duplicate a unique key, point a foreign
//! key at nothing, or leave a child without its parent stays as it was,
//! with the error as a warning; what strict mode refuses is a warning.
//! SPG read `update ignore t` as a table named `ignore` and refused
//! `delete ignore` as a syntax error. Rows are written in an UPDATE's
//! ORDER BY order, which decides the first to meet a duplicate key.

use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, err_of, exec_ok, query_rows, query_scalar,
};
use crate::e2e_table_locks_920::unique_dir;

fn warnings(my: &mut std::net::TcpStream) -> Vec<(String, String)> {
    (query_rows(my, "SHOW WARNINGS").into_iter())
        .map(|r| {
            (
                r[1].clone().unwrap_or_default(),
                r[2].clone().unwrap_or_default(),
            )
        })
        .collect()
}

#[test]
fn ignore_skips_the_rows_that_break_a_key() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    for sql in [
        "CREATE TABLE t (id int PRIMARY KEY, v int, u int UNIQUE)",
        "INSERT INTO t VALUES (1, 10, 1), (2, 20, 2), (3, 30, 3)",
        "UPDATE IGNORE t SET u = 2 WHERE id IN (1, 3)",
    ] {
        exec_ok(&mut my, sql);
    }
    let dup = (
        "1062".to_string(),
        "Duplicate entry '2' for key 't.u'".to_string(),
    );
    assert_eq!(warnings(&mut my), [dup.clone(), dup]);
    assert_eq!(
        query_scalar(&mut my, "SELECT GROUP_CONCAT(u ORDER BY id) FROM t"),
        "1,2,3"
    );
    // strict mode's refusal is a warning
    exec_ok(&mut my, "UPDATE IGNORE t SET v = 5 WHERE id = '1x'");
    assert_eq!(warnings(&mut my)[0].0, "1292");
    // the rows go in ORDER BY order: descending, none meets another's key
    exec_ok(&mut my, "UPDATE IGNORE t SET u = u + 1 ORDER BY id DESC");
    assert_eq!(warnings(&mut my), []);
    assert_eq!(
        err_of(&mut my, "UPDATE t SET u = u + 1 ORDER BY id").0,
        1062
    );
    exec_ok(&mut my, "UPDATE t SET u = u + 1 ORDER BY id DESC");
    assert_eq!(
        query_scalar(&mut my, "SELECT GROUP_CONCAT(u ORDER BY id) FROM t"),
        "3,4,5"
    );
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY)",
        "CREATE TABLE c (id int PRIMARY KEY, pid int, FOREIGN KEY (pid) REFERENCES p (id))",
        "INSERT INTO p VALUES (1), (2)",
        "INSERT INTO c VALUES (1, 1)",
        "DELETE IGNORE FROM p WHERE id IN (1, 2)",
    ] {
        exec_ok(&mut my, sql);
    }
    assert_eq!(warnings(&mut my)[0].0, "1451");
    assert_eq!(query_scalar(&mut my, "SELECT GROUP_CONCAT(id) FROM p"), "1");
    exec_ok(&mut my, "UPDATE IGNORE c SET pid = 9");
    let w = warnings(&mut my);
    assert_eq!(w[0].0, "1452");
    assert!(
        w[0].1.starts_with("Cannot add or update a child row"),
        "{w:?}"
    );
    assert_eq!(query_scalar(&mut my, "SELECT pid FROM c"), "1");
    // a table may be named `ignore`, written as MySQL requires
    exec_ok(&mut my, "CREATE TABLE `ignore` (a int)");
    exec_ok(&mut my, "INSERT INTO `ignore` VALUES (1)");
    exec_ok(&mut my, "UPDATE `ignore` SET a = 2");
    exec_ok(&mut my, "DELETE FROM `ignore` WHERE a = 2");
    assert_eq!(query_scalar(&mut my, "SELECT COUNT(*) FROM `ignore`"), "0");
}
