//! 9.2.0 — MySQL's `SLEEP(n)` sleeps `n` seconds on each row, as MySQL
//! 9.7 does, and NULL or a negative number is error 1210. SPG answered 0
//! at once, so a client that waited on it (a lock test, a back-off) never
//! waited. So does a SLEEP in INSERT's VALUES, once per row.

use std::time::{Duration, Instant};

use crate::common;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_scalar};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn sleep_sleeps() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let took = |my: &mut _, sql: &str, answer: &str| {
        let at = Instant::now();
        assert_eq!(query_scalar(my, sql), answer, "{sql}");
        at.elapsed()
    };
    assert!(took(&mut my, "SELECT SLEEP(0.3)", "0") >= Duration::from_millis(300));
    assert!(took(&mut my, "SELECT SLEEP('0.3')", "0") >= Duration::from_millis(300));
    let rows = "SELECT COUNT(*) FROM (SELECT SLEEP(0.2) FROM (SELECT 1 UNION ALL SELECT 2) x) y";
    assert!(took(&mut my, rows, "2") >= Duration::from_millis(400));
    exec_ok(&mut my, "CREATE TABLE t (a int, b int)");
    let at = Instant::now();
    exec_ok(
        &mut my,
        "INSERT INTO t VALUES (SLEEP(0.2), 1), (SLEEP(0.2), 2)",
    );
    assert!(at.elapsed() >= Duration::from_millis(400));
    assert_eq!(query_scalar(&mut my, "SELECT SUM(a) FROM t"), "0");
    for sql in ["SELECT SLEEP(-1)", "SELECT SLEEP(NULL)"] {
        assert_eq!(
            err_of(&mut my, sql),
            (
                1210,
                "HY000".to_string(),
                "Incorrect arguments to sleep.".to_string()
            )
        );
    }
}
