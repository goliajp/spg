//! 9.2.0 — a DML whose RETURNING calls a SQL function, or reads a
//! subquery, left its rows locked for good once its transaction ended.
//!
//! Such a statement reads as of its start and writes under a writer
//! version of its own. When the statement ended, its rows passed to the
//! transaction but its row locks did not: nothing ever released them, so
//! after `BEGIN; DELETE FROM ti RETURNING f(n); ROLLBACK;` the next
//! writer of that row, in a transaction or not, waited forever, where
//! PostgreSQL 18.6 answers `5` / `DELETE 1`. The same version also stood
//! apart from its own transaction: after `SELECT … FOR UPDATE`, the
//! transaction's own `UPDATE … RETURNING f(n)` of the row waited for
//! itself, and so did an `UPDATE` after a `SAVEPOINT`.
//!
//! Every connection here has a `statement_timeout` (and a read timeout on
//! its socket), so a statement that waits fails this test instead of
//! hanging it.

use crate::common;
use crate::e2e_copy_903::{Copied, ok, open, rows, run};
use crate::e2e_mysqlwire_query as my;
use std::net::TcpStream;

fn server(name: &str) -> (common::ChildGuard, String) {
    let nanos = common::unique_nanos();
    let dir = common::tmp_base().join(format!("spg-e2e-{name}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    (common::ChildGuard(raw), addrs.pgwire.unwrap())
}

fn conn(addr: &str) -> TcpStream {
    let mut c = open(addr);
    ok(&mut c, "SET statement_timeout = '5s'");
    c
}

fn setup(c: &mut TcpStream) {
    ok(
        c,
        "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql AS $$ SELECT $1 $$",
    );
    ok(c, "CREATE TABLE ti (id int, n int, t text)");
    ok(c, "INSERT INTO ti VALUES (1, 5, 'a')");
}

/// The statement's rows and tag, failing on any error (a lock wait that
/// timed out among them).
fn done(c: &mut TcpStream, sql: &str) -> (String, String) {
    let r: Copied = run(c, sql, "");
    assert_eq!(r.error, None, "{sql}");
    (r.rows, r.tag.unwrap_or_default())
}

#[test]
fn a_rolled_back_returning_call_leaves_no_row_locked() {
    let (_child, addr) = server("retcall-del");
    let mut c = conn(&addr);
    setup(&mut c);
    ok(&mut c, "BEGIN");
    assert_eq!(done(&mut c, "DELETE FROM ti RETURNING f(n)").0, "5\n");
    ok(&mut c, "ROLLBACK");
    ok(&mut c, "BEGIN");
    let got = done(&mut c, "DELETE FROM ti WHERE id = 1 RETURNING n");
    assert_eq!(got, ("5\n".into(), "DELETE 1".into()));
    ok(&mut c, "ROLLBACK");
    // another connection too
    let mut d = conn(&addr);
    let got = done(&mut d, "UPDATE ti SET n = 6 RETURNING n");
    assert_eq!(got, ("6\n".into(), "UPDATE 1".into()));
}

#[test]
fn an_update_returning_call_then_an_autocommit_update() {
    let (_child, addr) = server("retcall-upd");
    let mut c = conn(&addr);
    setup(&mut c);
    ok(&mut c, "BEGIN");
    assert_eq!(done(&mut c, "UPDATE ti SET n = 3 RETURNING f(n)").0, "3\n");
    ok(&mut c, "ROLLBACK");
    let got = done(&mut c, "UPDATE ti SET n = 4 RETURNING n");
    assert_eq!(got, ("4\n".into(), "UPDATE 1".into()));
    // a subquery in RETURNING reads as of the start the same way
    ok(&mut c, "BEGIN");
    let sub = "DELETE FROM ti RETURNING (SELECT max(n) FROM ti)";
    assert_eq!(done(&mut c, sub).0, "4\n");
    ok(&mut c, "ROLLBACK");
    assert_eq!(done(&mut c, "DELETE FROM ti RETURNING n").0, "4\n");
}

#[test]
fn a_writing_with_query_rolled_back_leaves_no_row_locked() {
    let (_child, addr) = server("retcall-cte");
    let mut c = conn(&addr);
    setup(&mut c);
    ok(&mut c, "BEGIN");
    let cte = "WITH d AS (DELETE FROM ti RETURNING n) SELECT * FROM d";
    assert_eq!(done(&mut c, cte).0, "5\n");
    ok(&mut c, "ROLLBACK");
    assert_eq!(done(&mut c, "DELETE FROM ti RETURNING n").0, "5\n");
}

#[test]
fn a_transaction_does_not_wait_for_its_own_row_locks() {
    let (_child, addr) = server("retcall-own");
    let mut c = conn(&addr);
    setup(&mut c);
    ok(&mut c, "BEGIN");
    assert_eq!(rows(&mut c, "SELECT n FROM ti FOR UPDATE"), "5\n");
    assert_eq!(done(&mut c, "UPDATE ti SET n = 6 RETURNING f(n)").0, "6\n");
    assert_eq!(done(&mut c, "DELETE FROM ti RETURNING f(n)").0, "6\n");
    ok(&mut c, "ROLLBACK");
    // a savepoint's writes, after the transaction locked the row
    ok(&mut c, "BEGIN");
    assert_eq!(rows(&mut c, "SELECT n FROM ti FOR UPDATE"), "5\n");
    ok(&mut c, "SAVEPOINT s");
    assert_eq!(done(&mut c, "UPDATE ti SET n = 7 RETURNING n").0, "7\n");
    ok(&mut c, "ROLLBACK TO s");
    assert_eq!(done(&mut c, "UPDATE ti SET n = 8 RETURNING f(n)").0, "8\n");
    ok(&mut c, "COMMIT");
    // a RETURNING call inside a savepoint taken back
    ok(&mut c, "BEGIN");
    ok(&mut c, "SAVEPOINT s");
    assert_eq!(done(&mut c, "UPDATE ti SET n = 9 RETURNING f(n)").0, "9\n");
    ok(&mut c, "ROLLBACK TO s");
    assert_eq!(done(&mut c, "UPDATE ti SET n = 10 RETURNING n").0, "10\n");
    ok(&mut c, "COMMIT");
    assert_eq!(rows(&mut c, "SELECT n FROM ti"), "10\n");
}

#[test]
fn a_returning_call_through_a_foreign_key() {
    let (_child, addr) = server("retcall-fk");
    let mut c = conn(&addr);
    setup(&mut c);
    ok(&mut c, "CREATE TABLE p (id int PRIMARY KEY)");
    ok(
        &mut c,
        "CREATE TABLE ch (id int, pid int REFERENCES p (id) ON DELETE CASCADE)",
    );
    ok(&mut c, "INSERT INTO p VALUES (1)");
    // the child this transaction wrote is no other writer's
    ok(&mut c, "BEGIN");
    ok(&mut c, "INSERT INTO ch VALUES (1, 1)");
    let del = "DELETE FROM p WHERE id = 1 RETURNING f(id)";
    assert_eq!(done(&mut c, del), ("1\n".into(), "DELETE 1".into()));
    ok(&mut c, "ROLLBACK");
    // and a child written under the statement's version leaves no claim
    ok(&mut c, "BEGIN");
    let ins = "INSERT INTO ch VALUES (2, 1) RETURNING f(pid)";
    assert_eq!(done(&mut c, ins).0, "1\n");
    ok(&mut c, "ROLLBACK");
    let mut d = conn(&addr);
    let got = done(&mut d, "DELETE FROM p RETURNING id");
    assert_eq!(got, ("1\n".into(), "DELETE 1".into()));
    assert_eq!(rows(&mut d, "SELECT count(*) FROM ch"), "0\n");
}

#[test]
fn the_mysql_wire_releases_the_rows_of_a_returning_subquery() {
    let (_guard, addr) = my::spawn();
    let mut s = my::auth_open_mode(&addr);
    my::exec_ok(&mut s, "CREATE TABLE ti (id int, n int, t text)");
    my::exec_ok(&mut s, "INSERT INTO ti VALUES (1, 5, 'a')");
    my::exec_ok(&mut s, "START TRANSACTION");
    let sub = "DELETE FROM ti RETURNING (SELECT n)";
    assert_eq!(my::query_rows(&mut s, sub), vec![vec![Some("5".into())]]);
    my::exec_ok(&mut s, "ROLLBACK");
    my::exec_ok(&mut s, "START TRANSACTION");
    my::exec_ok(&mut s, "DELETE FROM ti WHERE id = 1");
    my::exec_ok(&mut s, "ROLLBACK");
    my::exec_ok(&mut s, "UPDATE ti SET n = 6");
    let got = my::query_rows(&mut s, "SELECT n FROM ti");
    assert_eq!(got, vec![vec![Some("6".into())]]);
}
