//! 9.2.0 — a transaction that rolls back to a savepoint keeps what other
//! connections committed meanwhile.
//!
//! A transaction on its own copy of the database merges its catalog into
//! the committed one at COMMIT, against the catalog its copy started
//! from. ROLLBACK TO puts the copy back as it stood at the savepoint; the
//! starting point it is merged against has to go back with it. If the
//! copy went back and the starting point did not, a schema, function,
//! comment or grant another connection committed after the savepoint
//! looks like something this transaction dropped, and its COMMIT removes
//! it. PostgreSQL 18.6 keeps all four in every shape below.

use crate::common;
use crate::e2e_copy_903::{ok, open, rows};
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
    ok(c, "CREATE ROLE r1");
    ok(c, "CREATE TABLE t (id int PRIMARY KEY)");
    ok(c, "CREATE TABLE c (x int)");
}

/// What the other connection commits while the transaction is open.
fn others_commit(b: &mut TcpStream) {
    ok(b, "CREATE SCHEMA s1");
    ok(
        b,
        "CREATE FUNCTION f1() RETURNS int LANGUAGE sql AS $$ SELECT 7 $$",
    );
    ok(b, "COMMENT ON TABLE c IS 'note'");
    ok(b, "GRANT SELECT ON c TO r1");
}

fn assert_others_kept(c: &mut TcpStream, rows_left: &str) {
    let q = "SELECT count(*) FROM pg_namespace WHERE nspname = 's1'";
    assert_eq!(rows(c, q), "1\n", "schema");
    assert_eq!(rows(c, "SELECT f1()"), "7\n", "function");
    let q = "SELECT obj_description('c'::regclass, 'pg_class')";
    assert_eq!(rows(c, q), "note\n", "comment");
    let q = "SELECT has_table_privilege('r1', 'c', 'SELECT')";
    assert_eq!(rows(c, q), "t\n", "grant");
    let q = "SELECT string_agg(id::text, ',' ORDER BY id) FROM t";
    assert_eq!(rows(c, q), rows_left, "rows");
}

/// `begin` opens the transaction, `before_savepoint` runs before the
/// savepoint and `after_others` between the other connection's commits
/// and the ROLLBACK TO.
fn scenario(name: &str, begin: &str, before_savepoint: &[&str], after_others: &[&str]) {
    let (_child, addr) = server(name);
    let mut a = conn(&addr);
    setup(&mut a);
    let mut b = conn(&addr);
    ok(&mut a, begin);
    for sql in before_savepoint {
        ok(&mut a, sql);
    }
    ok(&mut a, "INSERT INTO t VALUES (1)");
    ok(&mut a, "SAVEPOINT s");
    ok(&mut a, "INSERT INTO t VALUES (2)");
    others_commit(&mut b);
    for sql in after_others {
        ok(&mut a, sql);
    }
    ok(&mut a, "ROLLBACK TO s");
    ok(&mut a, "COMMIT");
    assert_others_kept(&mut a, "1\n");
    assert_others_kept(&mut b, "1\n");
    assert_others_kept(&mut conn(&addr), "1\n");
}

#[test]
fn repeatable_read_rolls_back_to_a_savepoint() {
    scenario("spmb-rr", "BEGIN ISOLATION LEVEL REPEATABLE READ", &[], &[]);
}

#[test]
fn a_copy_rolls_back_to_a_savepoint() {
    // DDL moves the transaction onto its own copy
    let ddl = ["CREATE TABLE a (x int)"];
    scenario("spmb-copy-rc", "BEGIN", &ddl, &[]);
    let rr = "BEGIN ISOLATION LEVEL REPEATABLE READ";
    scenario("spmb-copy-rr", rr, &ddl, &[]);
}

#[test]
fn a_copy_brought_up_to_date_rolls_back_to_a_savepoint() {
    // the SELECT brings the copy up to date with the other commits after
    // the savepoint was taken
    let ddl = ["CREATE TABLE a (x int)"];
    let mid = ["SELECT count(*) FROM t"];
    scenario("spmb-fresh-rc", "BEGIN", &ddl, &mid);
    let rr = "BEGIN ISOLATION LEVEL REPEATABLE READ";
    scenario("spmb-fresh-rr", rr, &ddl, &mid);
}

#[test]
fn a_savepoint_in_place_then_a_copy() {
    let (_child, addr) = server("spmb-place");
    let mut a = conn(&addr);
    setup(&mut a);
    let mut b = conn(&addr);
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    ok(&mut a, "SAVEPOINT s");
    ok(&mut a, "CREATE TABLE a (x int)");
    ok(&mut a, "INSERT INTO t VALUES (2)");
    others_commit(&mut b);
    ok(&mut a, "SELECT count(*) FROM t");
    ok(&mut a, "ROLLBACK TO s");
    ok(&mut a, "COMMIT");
    assert_others_kept(&mut a, "1\n");
    assert_others_kept(&mut conn(&addr), "1\n");
}

/// What others commit after the ROLLBACK TO is measured against what the
/// copy holds then: the transaction changed none of it.
#[test]
fn others_commit_after_rolling_back_to_an_in_place_savepoint() {
    let (_child, addr) = server("spmb-after");
    let mut a = conn(&addr);
    setup(&mut a);
    let mut b = conn(&addr);
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO t VALUES (1)");
    ok(&mut a, "SAVEPOINT s");
    ok(&mut a, "CREATE TABLE a (x int)");
    ok(&mut a, "INSERT INTO t VALUES (2)");
    ok(&mut b, "COMMENT ON TABLE c IS 'v1'");
    ok(&mut a, "SELECT count(*) FROM t");
    ok(&mut b, "COMMENT ON TABLE c IS 'v2'");
    ok(&mut b, "CREATE SCHEMA s2");
    ok(&mut a, "ROLLBACK TO s");
    ok(&mut b, "COMMENT ON TABLE c IS 'v3'");
    ok(&mut b, "DROP SCHEMA s2");
    ok(&mut a, "COMMIT");
    for c in [&mut a, &mut b, &mut conn(&addr)] {
        let q = "SELECT obj_description('c'::regclass, 'pg_class')";
        assert_eq!(rows(c, q), "v3\n", "comment");
        let q = "SELECT count(*) FROM pg_namespace WHERE nspname = 's2'";
        assert_eq!(rows(c, q), "0\n", "dropped schema");
        let q = "SELECT string_agg(id::text, ',' ORDER BY id) FROM t";
        assert_eq!(rows(c, q), "1\n", "rows");
    }
}

// the MySQL dialect has no CREATE FUNCTION of its own; the other three are there
fn mysql_scenario(isolation: &str) {
    let (_guard, addr) = my::spawn();
    let mut a = my::auth_open_mode(&addr);
    my::exec_ok(&mut a, "CREATE TABLE t (id int PRIMARY KEY)");
    my::exec_ok(&mut a, "CREATE TABLE c (x int)");
    // connections open first: once a user exists the server asks for a password
    let mut b = my::auth_open_mode(&addr);
    let mut later = my::auth_open_mode(&addr);
    my::exec_ok(&mut a, "CREATE USER r1");
    my::exec_ok(&mut a, isolation);
    my::exec_ok(&mut a, "START TRANSACTION");
    my::exec_ok(&mut a, "INSERT INTO t VALUES (1)");
    my::exec_ok(&mut a, "SAVEPOINT s");
    my::exec_ok(&mut a, "INSERT INTO t VALUES (2)");
    my::exec_ok(&mut b, "CREATE SCHEMA s1");
    my::exec_ok(&mut b, "ALTER TABLE c COMMENT = 'note'");
    my::exec_ok(&mut b, "GRANT SELECT ON c TO r1");
    // brings the copy up to date with the other connection's commits
    my::query_rows(&mut a, "SELECT count(*) FROM t");
    my::exec_ok(&mut a, "ROLLBACK TO SAVEPOINT s");
    my::exec_ok(&mut a, "COMMIT");
    for s in [&mut a, &mut b, &mut later] {
        let q = "SELECT count(*) FROM information_schema.schemata WHERE schema_name = 's1'";
        assert_eq!(my::query_scalar(s, q), "1", "schema");
        let q = "SELECT table_comment FROM information_schema.tables WHERE table_name = 'c'";
        assert_eq!(my::query_scalar(s, q), "note", "comment");
        let q = "SELECT count(*) FROM information_schema.table_privileges \
                 WHERE table_name = 'c' AND grantee LIKE '%r1%' AND privilege_type = 'SELECT'";
        assert_eq!(my::query_scalar(s, q), "1", "grant");
        let q = "SELECT group_concat(id ORDER BY id) FROM t";
        assert_eq!(my::query_scalar(s, q), "1", "rows");
    }
}

#[test]
fn the_mysql_wire_rolls_back_to_a_savepoint() {
    mysql_scenario("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ");
    mysql_scenario("SET TRANSACTION ISOLATION LEVEL READ COMMITTED");
}
