//! 9.2.0 — a snapshot taken beside an open transaction keeps the rows that
//! transaction replaced. Once it had committed, a VACUUM or the background
//! autovacuum removed them under a `pg_dump` that was still reading, and
//! the dump was short with exit code 0.

use std::net::TcpStream;
use std::time::{Duration, Instant};

use crate::common::ChildGuard;
use crate::e2e_copy_query_to_stdout_round94::copy_out;
use crate::e2e_drop_column_920::{one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// B opens its transaction as `pg_dump` does, with `modes`.
fn dump_beside_a_vacuum(modes: &str) {
    let dir = unique_dir();
    let (child, mut c) = start(&dir);
    let _guard = ChildGuard(child);
    let (mut a, mut b) = (reconnect(&dir), reconnect(&dir));
    ok(&mut c, "CREATE TABLE t (id int PRIMARY KEY, name text)");
    ok(
        &mut c,
        "INSERT INTO t SELECT g, 'old' FROM generate_series(1, 300) g",
    );
    ok(&mut a, "BEGIN");
    ok(&mut a, "DELETE FROM t WHERE id = 1");
    ok(
        &mut a,
        "UPDATE t SET name = 'new' WHERE id BETWEEN 2 AND 200",
    );
    ok(&mut b, "BEGIN");
    ok(&mut b, &format!("SET TRANSACTION {modes}"));
    ok(&mut a, "COMMIT");
    ok(&mut c, "VACUUM t");
    let copied = copy_out(&mut b, "COPY t TO STDOUT");
    let mut lines: Vec<&str> = copied.lines().collect();
    lines.sort_unstable();
    let mut all: Vec<String> = (1..=300).map(|i| format!("{i}\told")).collect();
    all.sort_unstable();
    assert_eq!(lines, all);
}

#[test]
fn a_dump_reads_every_row_beside_a_vacuum() {
    dump_beside_a_vacuum("ISOLATION LEVEL REPEATABLE READ, READ ONLY");
}

#[test]
fn a_deferrable_dump_reads_every_row_beside_a_vacuum() {
    dump_beside_a_vacuum("ISOLATION LEVEL SERIALIZABLE, READ ONLY, DEFERRABLE");
}

#[test]
fn the_background_vacuum_keeps_what_an_open_snapshot_sees() {
    let dir = unique_dir();
    let (child, mut c) = start(&dir);
    let _guard = ChildGuard(child);
    let (mut a, mut b) = (reconnect(&dir), reconnect(&dir));
    ok(&mut c, "CREATE TABLE t (id int PRIMARY KEY, name text)");
    ok(
        &mut c,
        "INSERT INTO t SELECT g, 'old' FROM generate_series(1, 1500) g",
    );
    ok(&mut a, "BEGIN");
    ok(&mut a, "UPDATE t SET name = 'new'");
    ok(&mut b, "BEGIN ISOLATION LEVEL REPEATABLE READ");
    let sums = "SELECT count(*), count(*) FILTER (WHERE id = 1), \
                count(*) FILTER (WHERE name = 'old') FROM t";
    assert_eq!(one(&mut b, sums), "1500|1|1500");
    ok(&mut a, "COMMIT");
    let stat = |of: &str| format!("SELECT {of} FROM pg_stat_user_tables WHERE relname = 't'");
    for _ in 0..5 {
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(one(&mut b, sums), "1500|1|1500");
    }
    // the reads above prove nothing before a vacuum has run
    let deadline = Instant::now() + Duration::from_secs(30);
    while one(&mut c, &stat("autovacuum_count")) == "0" {
        assert!(Instant::now() < deadline, "no autovacuum ran");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(one(&mut b, sums), "1500|1|1500");
    ok(&mut b, "COMMIT");
    let deadline = Instant::now() + Duration::from_secs(5);
    while one(&mut c, &stat("n_dead_tup")) != "0" {
        assert!(Instant::now() < deadline, "the ended snapshot still holds");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The client's socket closes with its transaction open.
#[test]
fn a_dropped_connection_releases_what_its_snapshot_held() {
    let dir = unique_dir();
    let (child, mut c) = start(&dir);
    let _guard = ChildGuard(child);
    let (mut a, mut b) = (reconnect(&dir), reconnect(&dir));
    ok(&mut c, "CREATE TABLE t (id int PRIMARY KEY, name text)");
    ok(
        &mut c,
        "INSERT INTO t SELECT g, 'old' FROM generate_series(1, 300) g",
    );
    ok(&mut a, "BEGIN");
    ok(&mut a, "UPDATE t SET name = 'new'");
    ok(&mut b, "BEGIN ISOLATION LEVEL REPEATABLE READ");
    let old = "SELECT count(*) FROM t WHERE name = 'old'";
    assert_eq!(one(&mut b, old), "300");
    ok(&mut a, "COMMIT");
    let dead = "SELECT n_dead_tup FROM pg_stat_user_tables WHERE relname = 't'";
    ok(&mut c, "VACUUM t");
    assert_eq!(one(&mut c, dead), "300", "nothing was held");
    assert_eq!(one(&mut b, old), "300");
    drop(b);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        ok(&mut c, "VACUUM t");
        if one(&mut c, dead) == "0" {
            break;
        }
        assert!(Instant::now() < deadline, "the gone connection still holds");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The table whole, and what its indexes find.
fn state(s: &mut TcpStream) -> Vec<String> {
    [
        "SELECT id, name, up FROM t ORDER BY id",
        "SELECT name, up FROM t WHERE id = 2",
        "SELECT name, up FROM t WHERE id = 3",
        "SELECT count(*) FROM t WHERE up = 'OLD'",
        "SELECT count(*) FROM t WHERE up = 'NEW'",
        "SELECT id FROM t WHERE up = 'DONE'",
    ]
    .iter()
    .map(|sql| one(s, sql))
    .collect()
}

#[test]
fn a_kill_beside_a_held_snapshot_loses_nothing_vacuumed_around_it() {
    let dir = unique_dir();
    let (mut child, mut c) = start(&dir);
    let (mut a, mut b) = (reconnect(&dir), reconnect(&dir));
    ok(
        &mut c,
        "CREATE TABLE t (id int PRIMARY KEY, name text, \
         up text GENERATED ALWAYS AS (upper(name)) STORED)",
    );
    ok(&mut c, "CREATE INDEX t_up ON t (up)");
    ok(
        &mut c,
        "INSERT INTO t (id, name) SELECT g, 'old' FROM generate_series(1, 300) g",
    );
    ok(&mut a, "BEGIN");
    ok(&mut a, "DELETE FROM t WHERE id = 1");
    ok(
        &mut a,
        "UPDATE t SET name = 'new' WHERE id BETWEEN 2 AND 200",
    );
    ok(&mut b, "BEGIN ISOLATION LEVEL REPEATABLE READ");
    ok(&mut b, "INSERT INTO t (id, name) VALUES (999, 'open')");
    ok(&mut a, "COMMIT");
    ok(&mut c, "VACUUM t");
    for _ in 0..10 {
        ok(&mut c, "UPDATE t SET name = 'c' WHERE id = 2");
        ok(&mut c, "DELETE FROM t WHERE id = 3");
        ok(&mut c, "INSERT INTO t (id, name) VALUES (3, 'again')");
    }
    ok(
        &mut c,
        "DO $$ BEGIN UPDATE t SET name = 'done' WHERE id = 250; END $$",
    );
    ok(&mut c, "VACUUM t");
    assert_eq!(one(&mut b, "SELECT name FROM t WHERE id = 3"), "old");
    let before = state(&mut c);
    assert_eq!(before[1..], ["c|C", "again|AGAIN", "99", "197", "250"]);
    child.kill().unwrap();
    child.wait().unwrap();
    let (child, mut s) = start(&dir);
    let _guard = ChildGuard(child);
    assert_eq!(state(&mut s), before);
    ok(&mut s, "VACUUM t");
    assert_eq!(state(&mut s), before);
}

/// No vacuum: what the trigger's second update of the row takes out of the
/// index is still read by RETURNING, which reads as the statement began.
#[test]
fn a_trigger_writing_a_row_twice_leaves_what_returning_reads() {
    let dir = unique_dir();
    let (child, mut c) = start(&dir);
    let _guard = ChildGuard(child);
    for sql in [
        "CREATE TABLE t (id int PRIMARY KEY, name text)",
        "CREATE TABLE other (i int)",
        "INSERT INTO t SELECT g, 'old' FROM generate_series(1, 1500) g",
        "CREATE FUNCTION twice() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN UPDATE t SET name = 'new' WHERE id = 2; \
         UPDATE t SET name = 'newer' WHERE id = 2; RETURN NEW; END $$",
        "CREATE TRIGGER w BEFORE INSERT ON other FOR EACH ROW EXECUTE FUNCTION twice()",
    ] {
        ok(&mut c, sql);
    }
    let name = "SELECT name FROM t WHERE id = 2";
    let sql = format!("INSERT INTO other VALUES (1) RETURNING ({name})");
    assert_eq!(one(&mut c, &sql), "old");
    assert_eq!(one(&mut c, name), "newer");
}
