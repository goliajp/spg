use std::time::{Duration, Instant};

use crate::e2e_mysql_lock_tables_blocks_writer_920::{
    answer, connect, in_background, ok, spawn, still_waiting, unique_dir,
};
use crate::e2e_mysqlwire_stmt::{
    build_execute_int, read_packet, read_prepare_ok, send_prepare, write_packet,
};

#[test]
fn a_named_lock_waits_until_the_holder_releases_it() {
    let dir = unique_dir("named-release");
    let (_guard, addr) = spawn(&dir);
    let mut holder = connect(&addr);
    assert_eq!(ok(&mut holder, "SELECT GET_LOCK('shared', 0)"), ["1"]);

    let waiter = in_background(connect(&addr), "SELECT GET_LOCK('shared', 5)");
    still_waiting(&waiter, "GET_LOCK");
    assert_eq!(ok(&mut holder, "SELECT RELEASE_LOCK('shared')"), ["1"]);
    assert_eq!(answer(&waiter).0, Ok(vec!["1".into()]));
}

#[test]
fn a_prepared_named_lock_returns_zero_after_its_bound_timeout() {
    let dir = unique_dir("named-timeout");
    let (_guard, addr) = spawn(&dir);
    let mut holder = connect(&addr);
    let mut waiter = connect(&addr);
    assert_eq!(ok(&mut holder, "SELECT GET_LOCK('shared', 0)"), ["1"]);

    send_prepare(&mut waiter, "SELECT CAST(GET_LOCK('shared', ?) AS SIGNED)");
    let (id, columns, params) = read_prepare_ok(&mut waiter);
    assert_eq!((columns, params), (1, 1));
    let start = Instant::now();
    write_packet(&mut waiter, 0, &build_execute_int(id, 1));
    assert_eq!(read_packet(&mut waiter).1, [1]);
    let _ = read_packet(&mut waiter); // column definition
    let _ = read_packet(&mut waiter); // end of column definitions
    let (_, row) = read_packet(&mut waiter);
    assert_eq!(row, [0; 10]);
    assert!(start.elapsed() >= Duration::from_secs(1));
    let _ = read_packet(&mut waiter); // end of rows
    assert_eq!(ok(&mut waiter, "SELECT 42"), ["42"]);
}

#[test]
fn kill_query_interrupts_an_indefinite_named_lock_wait() {
    let dir = unique_dir("named-cancel");
    let (_guard, addr) = spawn(&dir);
    let mut holder = connect(&addr);
    let mut waiter = connect(&addr);
    assert_eq!(ok(&mut holder, "SELECT GET_LOCK('shared', 0)"), ["1"]);

    let id = ok(&mut waiter, "SELECT CONNECTION_ID()").remove(0);
    let waiter = in_background(waiter, "SELECT GET_LOCK('shared', -1)");
    still_waiting(&waiter, "GET_LOCK");
    ok(&mut holder, &format!("KILL QUERY {id}"));
    assert_eq!(answer(&waiter).0, Err(1317));
}

#[test]
fn a_named_lock_is_released_when_its_holder_disconnects() {
    let dir = unique_dir("named-holder-disconnect");
    let (_guard, addr) = spawn(&dir);
    let mut holder = connect(&addr);
    assert_eq!(ok(&mut holder, "SELECT GET_LOCK('shared', 0)"), ["1"]);

    let waiter = in_background(connect(&addr), "SELECT GET_LOCK('shared', 5)");
    still_waiting(&waiter, "GET_LOCK");
    drop(holder);
    assert_eq!(answer(&waiter).0, Ok(vec!["1".into()]));
}

#[test]
fn disconnecting_an_indefinite_waiter_releases_its_other_named_locks() {
    let dir = unique_dir("named-waiter-disconnect");
    let (_guard, addr) = spawn(&dir);
    let mut holder = connect(&addr);
    let mut waiter = connect(&addr);
    assert_eq!(ok(&mut holder, "SELECT GET_LOCK('shared', 0)"), ["1"]);
    assert_eq!(ok(&mut waiter, "SELECT GET_LOCK('other', 0)"), ["1"]);
    crate::e2e_mysqlwire_query::send_query(&mut waiter, "SELECT GET_LOCK('shared', -1)");

    waiter
        .set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    let error = waiter.peek(&mut [0]).unwrap_err();
    assert!(matches!(
        error.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ));
    drop(waiter);

    assert_eq!(ok(&mut holder, "SELECT GET_LOCK('other', 3)"), ["1"]);
}
