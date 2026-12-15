//! 9.2.0 — the TRIGGER privilege of a MySQL account. DROP TRIGGER names no
//! table, and SPG dropped any table's for any account; MySQL asks for
//! TRIGGER on the table, as CREATE does, and so do SHOW CREATE TRIGGER,
//! SHOW TRIGGERS and information_schema.TRIGGERS. A trigger that is not
//! there is said to be missing whatever the privilege. The body runs with
//! the definer's privileges, whoever fires it, and `DEFINER =` names
//! another account only for a superuser. Expected answers are MySQL
//! 9.7.4's.

use std::net::TcpStream;

use crate::e2e_mysql_privacy_920::{login, set_up};
use crate::e2e_mysqlwire_query::{err_of, exec_ok, query_rows};
use crate::e2e_table_locks_920::ok;

/// `t`, its trigger `t1` and a table only `su` reads; accounts `a` with
/// nothing, `b` with INSERT and TRIGGER on `t`.
fn server() -> (crate::common::ChildGuard, TcpStream, String, TcpStream) {
    let (child, mut pg, my) = set_up();
    let mut su = login(&my, "su");
    for sql in [
        "create table t (id int primary key, a int)",
        "create table secret (x int)",
        "insert into secret values (42)",
        "create trigger t1 before insert on t for each row set new.a = 7",
    ] {
        exec_ok(&mut su, sql);
    }
    ok(&mut pg, "GRANT INSERT, TRIGGER ON t TO b");
    (child, pg, my, su)
}

fn refused(s: &mut TcpStream, sql: &str, errno: u16, state: &str, words: &str) {
    let (n, st, msg) = err_of(s, sql);
    assert_eq!((n, st.as_str()), (errno, state), "{sql}: {msg}");
    assert!(msg.contains(words), "{sql}: {msg}");
}

#[test]
fn dropping_or_making_a_trigger_takes_trigger_on_its_table() {
    let (_child, _, my, mut su) = server();
    let mut a = login(&my, "a");
    let denied = "TRIGGER command denied to user 'a'@'";
    exec_ok(&mut su, "create database other");
    exec_ok(&mut su, "create table other.t (id int, a int)");
    exec_ok(
        &mut su,
        "create trigger other.o before insert on other.t for each row set new.a = 7",
    );
    for sql in [
        "drop trigger t1",
        "drop trigger if exists t1",
        "drop trigger other.o",
        "create trigger t2 before insert on t for each row set new.a = 1",
        // no word of whether the table, the trigger or the column is there
        "create trigger t1 before insert on t for each row set new.zz = 1",
        "create trigger t2 before insert on nosuch for each row set new.a = 1",
    ] {
        refused(&mut a, sql, 1142, "42000", denied);
    }
    refused(
        &mut a,
        "drop trigger nosuch",
        1360,
        "HY000",
        "Trigger does not exist",
    );
    refused(
        &mut a,
        "drop trigger nodb.t1",
        1049,
        "42000",
        "Unknown database 'nodb'",
    );
    exec_ok(&mut a, "drop trigger if exists nosuch");
    assert_eq!(
        query_rows(&mut a, "show warnings"),
        [["Note", "1360", "Trigger does not exist"].map(|v| Some(String::from(v)))]
    );
    // it is still there
    exec_ok(&mut su, "insert into t (id) values (1)");
    assert_eq!(
        query_rows(&mut su, "select a from t")[0][0].as_deref(),
        Some("7")
    );
    let mut b = login(&my, "b");
    exec_ok(&mut b, "drop trigger t1");
    exec_ok(
        &mut b,
        "create trigger t1 before insert on t for each row set new.a = 8",
    );
}

#[test]
fn a_trigger_is_shown_to_an_account_that_holds_trigger() {
    let (_child, _, my, _) = server();
    let mut a = login(&my, "a");
    let denied = "Access denied; you need (at least one of) the TRIGGER privilege(s) for this \
                  operation";
    refused(&mut a, "show create trigger t1", 1227, "42000", denied);
    refused(
        &mut a,
        "show create trigger nosuch",
        1360,
        "HY000",
        "Trigger does not exist",
    );
    let listed = "select trigger_name from information_schema.triggers";
    let none: [Vec<Option<String>>; 0] = [];
    assert_eq!(query_rows(&mut a, listed), none);
    assert_eq!(query_rows(&mut a, "show triggers"), none);
    let mut b = login(&my, "b");
    assert_eq!(query_rows(&mut b, "show create trigger t1").len(), 1);
    assert_eq!(query_rows(&mut b, listed), [[Some(String::from("t1"))]]);
    assert_eq!(query_rows(&mut b, "show triggers").len(), 1);
}

#[test]
fn a_body_runs_with_its_definers_privileges() {
    let (_child, mut pg, my, mut su) = server();
    let mut b = login(&my, "b");
    exec_ok(&mut b, "drop trigger t1");
    // the one who fires it may do what the definer may not
    exec_ok(
        &mut b,
        "create trigger t1 before insert on t for each row set new.a = (select x from secret)",
    );
    ok(&mut pg, "GRANT UPDATE ON t TO b");
    refused(
        &mut su,
        "insert into t (id) values (1)",
        1142,
        "42000",
        "SELECT command denied to user 'b'@'%' for table 'secret'",
    );
    // so is a function it may not call
    ok(
        &mut pg,
        "CREATE FUNCTION f7() RETURNS int LANGUAGE sql AS 'SELECT 7'",
    );
    ok(&mut pg, "REVOKE EXECUTE ON FUNCTION f7() FROM PUBLIC");
    exec_ok(&mut b, "drop trigger t1");
    exec_ok(
        &mut b,
        "create trigger t1 before insert on t for each row set new.a = f7()",
    );
    let (_, _, words) = err_of(&mut su, "insert into t (id) values (1)");
    assert!(words.contains("f7"), "{words}");
    // a query that does not run is refused too
    exec_ok(&mut b, "drop trigger t1");
    exec_ok(
        &mut b,
        "create trigger t1 before insert on t for each row \
         set new.a = if(1 = 2, (select x from secret), 1)",
    );
    refused(
        &mut su,
        "insert into t (id) values (1)",
        1142,
        "42000",
        "SELECT command denied to user 'b'@'%' for table 'secret'",
    );
    exec_ok(&mut su, "drop trigger t1");
    exec_ok(
        &mut su,
        "create trigger t1 before insert on t for each row set new.a = (select x from secret)",
    );
    exec_ok(&mut b, "insert into t (id) values (2)");
    // writing a column of NEW takes UPDATE on it, reading one SELECT
    ok(&mut pg, "REVOKE UPDATE ON t FROM b");
    exec_ok(&mut su, "drop trigger t1");
    exec_ok(
        &mut b,
        "create trigger t1 before insert on t for each row set new.a = new.id",
    );
    refused(
        &mut su,
        "insert into t (id) values (3)",
        1143,
        "42000",
        "UPDATE command denied to user 'b'@'%' for column 'a' in table 't'",
    );
    ok(&mut pg, "GRANT UPDATE ON t TO b");
    refused(
        &mut su,
        "insert into t (id) values (3)",
        1143,
        "42000",
        "SELECT command denied to user 'b'@'%' for column 'id' in table 't'",
    );
    ok(&mut pg, "GRANT SELECT ON t TO b");
    exec_ok(&mut su, "insert into t (id) values (3)");
    let some = |v: &[&str]| v.iter().map(|x| Some(String::from(*x))).collect::<Vec<_>>();
    assert_eq!(
        query_rows(&mut su, "select id, a from t order by id"),
        [some(&["2", "42"]), some(&["3", "3"])]
    );
}

#[test]
fn a_definer_other_than_oneself_takes_a_superuser() {
    let (_child, _, my, mut su) = server();
    let mut b = login(&my, "b");
    let body = "trigger d before insert on t for each row set new.a = 1";
    for (definer, kept) in [
        ("current_user", "`b`@`%`"),
        ("current_user()", "`b`@`%`"),
        ("`b`@`%`", "`b`@`%`"),
        ("b", "`b`@`%`"),
        ("'b'@'%'", "`b`@`%`"),
    ] {
        exec_ok(&mut b, &format!("create definer = {definer} {body}"));
        let shown = query_rows(&mut b, "show create trigger d")[0][2].clone();
        let want = format!("CREATE DEFINER={kept} TRIGGER `d` BEFORE INSERT ON `t`");
        assert!(shown.as_ref().unwrap().starts_with(&want), "{shown:?}");
        exec_ok(&mut b, "drop trigger d");
    }
    refused(
        &mut b,
        &format!("create definer = su@'%' {body}"),
        1227,
        "42000",
        "Access denied; you need (at least one of) the SUPER or SET_ANY_DEFINER privilege(s) \
         for this operation",
    );
    exec_ok(
        &mut su,
        &format!("create definer = nobody@localhost {body}"),
    );
    let warned = query_rows(&mut su, "show warnings");
    assert_eq!(
        warned[0][2].as_deref(),
        Some("The user specified as a definer ('nobody'@'localhost') does not exist")
    );
}
