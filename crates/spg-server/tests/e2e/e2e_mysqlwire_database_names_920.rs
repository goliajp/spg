//! 9.2.0 — a MySQL name `db.t` is table `t` of database `db`, whichever
//! database the session is on, as MySQL 9.7 reads it: reads and writes
//! reach that table, CREATE TABLE makes it there, a database there is
//! none of answers 1049 `Unknown database`, and a missing table of one
//! that exists 1146 naming that database. SPG dropped the database part,
//! so `insert into a.t` in database `b` wrote `b.t`, without an error.

use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_scalar};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_qualified_name_reaches_its_database() {
    let dir = unique_dir();
    let spawn = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .with_mysqlwire()
            .spawn();
        (common::ChildGuard(raw), addrs)
    };
    let (mut guard, addrs) = spawn();
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    for sql in [
        "CREATE DATABASE a",
        "USE a",
        "CREATE TABLE t (x int)",
        "INSERT INTO t VALUES (1)",
        "CREATE DATABASE b",
        "USE b",
        "CREATE TABLE t (x int)",
        "INSERT INTO t VALUES (2), (3)",
        "INSERT INTO a.t VALUES (10)",
        "UPDATE a.t SET x = x + 1 WHERE x = 10",
        "CREATE TABLE a.t2 (y int)",
        "INSERT INTO a.t2 VALUES (5)",
    ] {
        exec_ok(&mut my, sql);
    }
    assert_eq!(query_scalar(&mut my, "SELECT COUNT(*) FROM t"), "2");
    assert_eq!(err_of(&mut my, "SELECT COUNT(*) FROM nosuch.t").0, 1049);
    assert_eq!(
        err_of(&mut my, "SELECT COUNT(*) FROM a.nosuch"),
        (
            1146,
            "42S02".to_string(),
            "Table 'a.nosuch' doesn't exist".to_string()
        )
    );
    assert_eq!(err_of(&mut my, "CREATE TABLE nosuch.t (x int)").0, 1049);
    let _ = guard.0.kill();
    let _ = guard.0.wait();
    let (_guard, addrs) = spawn();
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    exec_ok(&mut my, "USE a");
    assert_eq!(
        query_scalar(&mut my, "SELECT GROUP_CONCAT(x ORDER BY x) FROM t"),
        "1,11"
    );
    assert_eq!(query_scalar(&mut my, "SELECT GROUP_CONCAT(y) FROM t2"), "5");
    assert_eq!(
        query_scalar(&mut my, "SELECT GROUP_CONCAT(x ORDER BY x) FROM b.t"),
        "2,3"
    );
    // a DROP names its database too
    exec_ok(&mut my, "USE b");
    exec_ok(&mut my, "CREATE TABLE t2 (z int)");
    exec_ok(&mut my, "DROP TABLE a.t2");
    assert_eq!(err_of(&mut my, "SELECT COUNT(*) FROM a.t2").0, 1146);
    assert_eq!(query_scalar(&mut my, "SELECT COUNT(*) FROM t2"), "0");
}
