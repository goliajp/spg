//! A session's temporary namespace, as on PostgreSQL 18.6: `pg_temp_N`
//! comes with `pg_toast_temp_N`, both owned by the role that first put a
//! temporary object there, and both stay in `pg_namespace` once used, past
//! the objects, the session and a restart. Making a temporary object needs
//! TEMPORARY on the database, which PUBLIC holds, not CREATE on `public`:
//! SPG refused every temporary table to a role without that CREATE.

use crate::e2e_drop_column_920::{reconnect, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const LISTED: &str = "select nspname, nspowner::regrole from pg_namespace \
                      where nspname like 'pg_%temp%' order by nspname";

#[test]
fn a_temporary_namespace_stays_once_used() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    assert_eq!(ok(&mut s, LISTED), Vec::<String>::new());
    for sql in [
        "create role rr login",
        "set role rr",
        "create temp table t (a int)",
        "create temp sequence q",
        "create temp view v as select 1",
        "insert into t values (1)",
        "drop table t",
        "drop sequence q",
        "drop view v",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, LISTED),
        vec!["pg_temp_1|rr", "pg_toast_temp_1|rr"]
    );
    // another session sees them, and one that makes its own in a transaction keeps it
    let mut other = reconnect(&dir);
    for sql in ["begin", "create temp table o (a int)", "commit"] {
        ok(&mut other, sql);
    }
    let want = vec![
        "pg_temp_1|rr",
        "pg_temp_2|bench",
        "pg_toast_temp_1|rr",
        "pg_toast_temp_2|bench",
    ];
    assert_eq!(ok(&mut s, LISTED), want);
    // a temporary table of the same name in each session is each session's own
    for sql in [
        "create temp table o (a int)",
        "insert into o values (1), (2)",
    ] {
        ok(&mut s, sql);
    }
    ok(&mut other, "insert into o values (3)");
    assert_eq!(ok(&mut s, "select count(*) from o"), vec!["2"]);
    assert_eq!(
        ok(
            &mut other,
            "select count(*), pg_my_temp_schema()::regnamespace from o"
        ),
        vec!["1|pg_temp_2"]
    );
    drop(other);
    // read back from the snapshot, not by replaying the log
    ok(&mut s, "reset role");
    ok(&mut s, "checkpoint");
    child.kill().unwrap();
    child.wait().unwrap();
    let (next, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(next);
    assert_eq!(ok(&mut s, LISTED), want);
    assert_eq!(
        ok(
            &mut s,
            "select 'pg_toast_temp_1'::regnamespace::oid::regnamespace"
        ),
        vec!["pg_toast_temp_1"]
    );
}

#[test]
fn a_temporary_object_needs_temporary_on_the_database() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create role rr login",
        "revoke temporary on database spg from public",
        "set role rr",
    ] {
        ok(&mut s, sql);
    }
    let (e, _) = err_detail(&mut s, "create temp table t (a int)");
    assert!(
        e.ends_with("permission denied to create temporary tables in database \"spg\""),
        "{e}"
    );
    for sql in [
        "reset role",
        "grant temporary on database spg to public",
        "set role rr",
        "create temp table t (a int)",
    ] {
        ok(&mut s, sql);
    }
    // a table outside the session's namespace still needs CREATE on public
    let (e, _) = err_detail(&mut s, "create table u (a int)");
    assert!(e.ends_with("permission denied for schema public"), "{e}");
}
