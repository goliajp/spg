//! 9.2.0 — `pg_stat_xact_user_tables`, a session's own counts not yet
//! handed to the cumulative statistics, as PostgreSQL 18.6 keeps them:
//! the scans and row writes of its transaction, its sessions apart, kept
//! across transactions until one ends a second after the counts began.
//! SPG answered 0 for every count.

use crate::e2e_drop_column_920::{one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const COUNTS: &str = "select concat_ws(':', seq_scan, seq_tup_read, idx_scan, idx_tup_fetch, \
                      n_tup_ins, n_tup_upd, n_tup_del) from pg_stat_xact_user_tables \
                      where relname = 'xs'";

#[test]
fn a_sessions_own_counts_are_kept_until_handed_on() {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut a, "create table xs (x int primary key, y int)");
    ok(&mut a, "select pg_sleep(1.1)");
    ok(&mut a, "begin");
    ok(
        &mut a,
        "insert into xs select g, g from generate_series(1, 10) g",
    );
    ok(&mut a, "select * from xs where x = 4");
    ok(&mut a, "select count(*) from xs");
    ok(&mut a, "update xs set y = 0 where y = 1");
    ok(&mut a, "delete from xs where y = 2");
    // three scans of ten rows: the count, the update's, the delete's
    assert_eq!(one(&mut a, COUNTS), "3:30:1:1:10:1:1");
    // another session sees none of them
    let mut b = reconnect(&dir);
    assert_eq!(one(&mut b, COUNTS), "0:0:0:0:0:0:0");
    ok(&mut a, "commit");
    // within the second the counts stay
    assert_eq!(one(&mut a, COUNTS), "3:30:1:1:10:1:1");
    ok(&mut a, "select pg_sleep(1.1)");
    assert_eq!(one(&mut a, COUNTS), "0:0:0:0:0:0:0");
}

/// A statement run again on the transaction path, as a SELECT calling a
/// function that writes is, counts its scans once; a transaction block
/// keeps its counts however long it runs. Values are PostgreSQL 18.6's.
#[test]
fn a_statement_run_again_and_a_long_block_count_as_postgres_counts() {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut a, "create table xs (x int primary key, y int)");
    ok(&mut a, "create table xw (a int)");
    ok(
        &mut a,
        "create function xf() returns int language sql as 'insert into xw values (1) returning 1'",
    );
    ok(&mut a, "insert into xs values (1, 1), (2, 2)");
    ok(&mut a, "select pg_sleep(1.1)");
    ok(&mut a, "select xf() from xs");
    let both = "select string_agg(concat_ws(':', seq_scan, seq_tup_read, idx_scan, n_tup_ins), ',' \
                order by relname) from pg_stat_xact_user_tables where relname in ('xs', 'xw')";
    assert_eq!(one(&mut a, both), "1:2:0:0,0:0:2");
    ok(&mut a, "select pg_sleep(1.1)");
    ok(&mut a, "begin");
    ok(&mut a, "select count(*) from xs");
    ok(&mut a, "select pg_sleep(1.1)");
    assert_eq!(one(&mut a, COUNTS), "1:2:0:0:0:0:0");
    ok(&mut a, "commit");
}

/// A SELECT through Parse, Bind and Execute counts its scans as one sent
/// as a query does.
#[test]
fn an_extended_query_counts_its_scans() {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut a, "create table xs (x int primary key, y int)");
    ok(&mut a, "insert into xs values (1, 1), (2, 2)");
    ok(&mut a, "select pg_sleep(1.1)");
    ok(&mut a, "begin");
    for sql in ["select count(*) from xs", "select y from xs where x = 2"] {
        crate::e2e_from_item_describe_wire_v7410::describe_and_run(&mut a, sql, &[]);
    }
    assert_eq!(one(&mut a, COUNTS), "1:2:1:1:0:0:0");
    ok(&mut a, "commit");
}
