use super::{open, spawn};
use crate::e2e_table_locks_920::{ok, q};

#[test]
fn database_wide_cluster_preserves_transaction_error_and_rollback() {
    let (_child, addrs) = spawn();
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    ok(&mut s, "CREATE TABLE t (id int PRIMARY KEY)");
    ok(&mut s, "INSERT INTO t VALUES (1)");
    let blocked = "25001 CLUSTER cannot run inside a transaction block";
    for sql in [
        "INSERT INTO t VALUES (2); CLUSTER; INSERT INTO t VALUES (3)",
        "INSERT INTO t VALUES (2); CLUSTER",
    ] {
        assert_eq!(q(&mut s, sql).unwrap_err(), blocked);
        assert_eq!(ok(&mut s, "SELECT id FROM t ORDER BY id"), ["1"]);
    }
    let routine = "DO $$ BEGIN CLUSTER; END $$";
    assert_eq!(
        q(&mut s, routine).unwrap_err(),
        "25001 CLUSTER cannot be executed from a function"
    );
    assert_eq!(
        q(&mut s, &format!("SELECT 1; {routine}")).unwrap_err(),
        blocked
    );
    for sql in ["CLUSTER", routine] {
        assert_eq!(
            q(&mut s, &format!("BEGIN; INSERT INTO t VALUES (2); {sql}")).unwrap_err(),
            blocked
        );
        assert!(q(&mut s, "SELECT 1").unwrap_err().starts_with("25P02 "));
        ok(&mut s, "ROLLBACK");
        assert_eq!(ok(&mut s, "SELECT id FROM t ORDER BY id"), ["1"]);
    }
}

#[test]
fn cluster_on_partitioned_table_needs_its_own_transaction() {
    let (_child, addrs) = spawn();
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    ok(
        &mut s,
        "CREATE TABLE p (id int PRIMARY KEY) PARTITION BY RANGE (id)",
    );
    ok(
        &mut s,
        "CREATE TABLE p0 PARTITION OF p FOR VALUES FROM (0) TO (10)",
    );
    let parent = "CLUSTER p USING p_pkey";
    ok(&mut s, parent);
    ok(&mut s, "BEGIN");
    assert_eq!(
        q(&mut s, parent).unwrap_err(),
        "25001 CLUSTER cannot run inside a transaction block"
    );
    ok(&mut s, "ROLLBACK");
    assert_eq!(
        q(&mut s, &format!("DO $$ BEGIN {parent}; END $$")).unwrap_err(),
        "25001 CLUSTER cannot be executed from a function"
    );
    ok(&mut s, "BEGIN");
    ok(&mut s, "CLUSTER p0 USING p0_pkey");
    ok(&mut s, "ROLLBACK");
}

#[test]
fn cluster_in_plpgsql_function_reaches_the_same_maintenance_checks() {
    let (_child, addrs) = spawn();
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    ok(&mut s, "CREATE TABLE t (id int PRIMARY KEY)");
    ok(
        &mut s,
        "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN CLUSTER; RETURN 1; END $$",
    );
    ok(
        &mut s,
        "CREATE FUNCTION g() RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN CLUSTER t USING t_pkey; RETURN 2; END $$",
    );
    assert_eq!(
        q(&mut s, "SELECT f()").unwrap_err(),
        "25001 CLUSTER cannot be executed from a function"
    );
    assert_eq!(ok(&mut s, "SELECT g()"), ["2"]);
}

#[test]
fn previously_committed_do_blocks_with_cluster_replay_their_writes() {
    use crate::common::ChildGuard;
    use crate::e2e_table_locks_920::{connect, spawn, unique_dir};
    use crate::e2e_variadic_builtin_overload_920::auto_commit_record;

    let dir = unique_dir();
    let log: Vec<u8> = [
        "CREATE TABLE t (id int PRIMARY KEY)",
        "CREATE TABLE p (id int PRIMARY KEY) PARTITION BY RANGE (id)",
        "DO $$ BEGIN INSERT INTO t VALUES (1); CLUSTER; END $$",
        "DO $$ BEGIN INSERT INTO t VALUES (2); CLUSTER p USING p_pkey; END $$",
    ]
    .into_iter()
    .flat_map(auto_commit_record)
    .collect();
    std::fs::write(dir.join("d.wal"), log).unwrap();
    let (child, addr) = spawn(&dir);
    let _child = ChildGuard(child);
    let mut s = connect(&addr);
    assert_eq!(ok(&mut s, "SELECT id FROM t ORDER BY id"), ["1", "2"]);
}
