//! 9.2.0 — MySQL's transaction characteristics, as MySQL 9.7 sets them:
//! `SET SESSION TRANSACTION` and `SET transaction_isolation` change the
//! session's default, `SET TRANSACTION` only the next transaction's (and
//! inside one is error 1568), `SET GLOBAL` the default of the sessions
//! that start after it; a read-only session refuses an autocommit write
//! (1792). SPG took them all as PostgreSQL's `SET TRANSACTION`, which
//! outside a block changes nothing, so a session that asked for READ
//! COMMITTED kept REPEATABLE READ and never saw what others committed.

use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, err_of, exec_ok, query_rows, query_scalar,
};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn mysql_sets_its_isolation_as_mysql_does() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let addr = addrs.mysqlwire.expect("mysql");
    let mut a = auth_open_mode_with_db(&addr, "app");
    let mut b = auth_open_mode_with_db(&addr, "app");
    a.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    exec_ok(&mut a, "CREATE TABLE t (id int PRIMARY KEY)");
    let level = |s: &mut _| query_scalar(s, "SELECT @@transaction_isolation");
    assert_eq!(level(&mut a), "REPEATABLE-READ");
    // the session's default, which a transaction then reads by
    exec_ok(
        &mut a,
        "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED",
    );
    assert_eq!(level(&mut a), "READ-COMMITTED");
    exec_ok(&mut a, "BEGIN");
    assert_eq!(query_scalar(&mut a, "SELECT COUNT(*) FROM t"), "0");
    exec_ok(&mut b, "INSERT INTO t VALUES (1)");
    assert_eq!(query_scalar(&mut a, "SELECT COUNT(*) FROM t"), "1");
    // the variable is the session's default, not the open transaction's level
    exec_ok(
        &mut a,
        "SET SESSION TRANSACTION ISOLATION LEVEL SERIALIZABLE",
    );
    assert_eq!(level(&mut a), "SERIALIZABLE");
    let shown = query_rows(&mut a, "SHOW VARIABLES LIKE 'transaction_isolation'");
    assert_eq!(shown[0][1].as_deref(), Some("SERIALIZABLE"));
    exec_ok(
        &mut a,
        "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED",
    );
    let busy = "Transaction characteristics can't be changed while a transaction is in progress";
    assert_eq!(
        err_of(&mut a, "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE"),
        (1568, "25001".to_string(), busy.to_string())
    );
    exec_ok(&mut a, "COMMIT");
    // the next transaction alone: REPEATABLE READ keeps its first snapshot
    exec_ok(&mut a, "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ");
    assert_eq!(level(&mut a), "READ-COMMITTED");
    exec_ok(&mut a, "BEGIN");
    assert_eq!(query_scalar(&mut a, "SELECT COUNT(*) FROM t"), "1");
    exec_ok(&mut b, "INSERT INTO t VALUES (2)");
    assert_eq!(query_scalar(&mut a, "SELECT COUNT(*) FROM t"), "1");
    exec_ok(&mut a, "COMMIT");
    exec_ok(&mut a, "BEGIN");
    exec_ok(&mut b, "INSERT INTO t VALUES (3)");
    assert_eq!(query_scalar(&mut a, "SELECT COUNT(*) FROM t"), "3");
    exec_ok(&mut a, "COMMIT");
    // the variable's spellings
    exec_ok(
        &mut a,
        "SET @@session.transaction_isolation = 'SERIALIZABLE'",
    );
    assert_eq!(level(&mut a), "SERIALIZABLE");
    assert_eq!(
        err_of(&mut a, "SET transaction_isolation = 'BOGUS'").0,
        1231
    );
    // GLOBAL is the default of a session that starts later
    exec_ok(
        &mut a,
        "SET GLOBAL TRANSACTION ISOLATION LEVEL READ UNCOMMITTED",
    );
    assert_eq!(level(&mut a), "SERIALIZABLE");
    assert_eq!(
        query_scalar(&mut a, "SELECT @@global.transaction_isolation"),
        "READ-UNCOMMITTED"
    );
    let mut c = auth_open_mode_with_db(&addr, "app");
    assert_eq!(level(&mut c), "READ-UNCOMMITTED");
    // a read-only session refuses an autocommit write
    exec_ok(&mut a, "SET SESSION TRANSACTION READ ONLY");
    assert_eq!(err_of(&mut a, "INSERT INTO t VALUES (9)").0, 1792);
    exec_ok(&mut a, "SET SESSION TRANSACTION READ WRITE");
    exec_ok(&mut a, "INSERT INTO t VALUES (9)");
}

/// PostgreSQL's `default_transaction_read_only` holds for a statement
/// outside a block too, which is a transaction of its own: SPG wrote.
#[test]
fn a_read_only_default_refuses_an_autocommit_write() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let pg = addrs.pgwire.expect("pgwire");
    let mut s = crate::e2e_database_names_920::login(&pg, None).unwrap();
    let ok = crate::e2e_table_locks_920::ok;
    ok(&mut s, "CREATE TABLE ro (a int)");
    ok(&mut s, "SET default_transaction_read_only = on");
    let e =
        crate::e2e_table_locks_920::q(&mut s, "INSERT INTO ro VALUES (1)").expect_err("read only");
    assert!(
        e.contains("cannot execute INSERT in a read-only transaction"),
        "{e}"
    );
    ok(&mut s, "SET default_transaction_read_only = off");
    ok(&mut s, "INSERT INTO ro VALUES (2)");
    assert_eq!(ok(&mut s, "SELECT count(*) FROM ro"), ["1"]);
}
