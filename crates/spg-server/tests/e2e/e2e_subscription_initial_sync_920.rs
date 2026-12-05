//! 9.2.0 — a subscription's initial table copy. PostgreSQL's default
//! (`copy_data = true`) copies the rows a published table holds, read in
//! a snapshot taken with a start position, then applies the changes that
//! commit after that position: no row is lost or applied twice while the
//! publisher keeps writing. `REFRESH PUBLICATION` does the same for a
//! table newly added to the publication, which reaches the subscriber
//! only then. A subscriber killed with SIGKILL keeps what it copied, or
//! copies again from the start.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};
use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

const N: i32 = 200;
const M: i32 = 300;

fn publisher(dir: &Path) -> (common::ChildGuard, common::ServerAddrs) {
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .with_repl()
        .with_logical_wal()
        .with_pgwire()
        .spawn();
    (common::ChildGuard(child), addrs)
}

fn subscriber(dir: &Path) -> (common::ChildGuard, TcpStream) {
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("s.db"))
        .arg("-")
        .arg_path(&dir.join("s.wal"))
        .with_pgwire()
        .spawn();
    let s = connect(&addrs.pgwire.expect("subscriber pgwire"));
    (common::ChildGuard(child), s)
}

/// A table's whole content, in key order.
fn content(s: &mut TcpStream, table: &str) -> String {
    let sql = format!(
        "SELECT count(*)::text || '/' || coalesce(string_agg(id::text || ':' || v, ',' ORDER BY id, v), '') FROM {table}"
    );
    ok(s, &sql).concat()
}

/// Polls until the subscriber's `table` matches the publisher's, or thirty
/// seconds pass; returns both.
fn reconcile(p: &mut TcpStream, s: &mut TcpStream, table: &str) -> (String, String) {
    let want = content(p, table);
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut got = content(s, table);
    while got != want && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        got = content(s, table);
    }
    (want, got)
}

/// Writes rows `from..to` to `t` and `k`, some in transactions (one rolled
/// back), a little apart so the subscription's copy lands among them.
fn write_rows(addr: String, from: i32, to: i32) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut w = connect(&addr);
        for i in from..to {
            if i % 7 == 0 {
                ok(&mut w, "BEGIN");
                ok(&mut w, &format!("INSERT INTO t VALUES ({i}, 'tx{i}')"));
                ok(&mut w, &format!("INSERT INTO k VALUES ({i}, 'tx{i}')"));
                ok(&mut w, "COMMIT");
            } else if i % 11 == 0 {
                ok(&mut w, "BEGIN");
                ok(&mut w, &format!("INSERT INTO t VALUES ({}, 'gone')", -i));
                ok(&mut w, "ROLLBACK");
                ok(&mut w, &format!("INSERT INTO t VALUES ({i}, 'v{i}')"));
                ok(&mut w, &format!("INSERT INTO k VALUES ({i}, 'v{i}')"));
            } else {
                ok(&mut w, &format!("INSERT INTO t VALUES ({i}, 'v{i}')"));
                ok(&mut w, &format!("INSERT INTO k VALUES ({i}, 'v{i}')"));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    })
}

#[test]
fn e2e_subscription_initial_sync_920() {
    let dir = unique_dir();
    let (_p, p_addrs) = publisher(&dir);
    let p_addr = p_addrs.pgwire.expect("publisher pgwire");
    let mut p = connect(&p_addr);
    let (mut s_guard, mut s) = subscriber(&dir);
    // a keyed table and one without a replica identity
    for sql in [
        "CREATE TABLE t (id INT PRIMARY KEY, v TEXT)",
        "CREATE TABLE k (id INT, v TEXT)",
    ] {
        ok(&mut p, sql);
        ok(&mut s, sql);
    }
    ok(
        &mut p,
        &format!("INSERT INTO t SELECT g, 'v' || g FROM generate_series(1, {N}) g"),
    );
    ok(
        &mut p,
        &format!("INSERT INTO k SELECT g, 'v' || g FROM generate_series(1, {N}) g"),
    );
    ok(&mut p, "CREATE PUBLICATION pb FOR TABLE t, k");
    let repl = p_addrs.repl.expect("repl");
    let (host, port) = repl.split_once(':').expect("host:port");
    let conn = format!("CONNECTION 'host={host} port={port}'");

    // the publisher keeps writing while the subscription copies
    let writer = write_rows(p_addr.clone(), N + 1, N + 1 + M);
    std::thread::sleep(Duration::from_millis(100));
    ok(
        &mut s,
        &format!("CREATE SUBSCRIPTION sb {conn} PUBLICATION pb"),
    );
    writer.join().expect("writer");
    let want = format!("{}", N + M);
    assert_eq!(
        ok(&mut p, "SELECT count(*) FROM t"),
        vec![want.clone()],
        "the publisher holds N + M rows"
    );
    for table in ["t", "k"] {
        let (want, got) = reconcile(&mut p, &mut s, table);
        assert_eq!(got, want, "{table}: the copy and the changes after it");
    }

    // SIGKILL the subscriber; it comes back with the same rows and goes on
    drop(s);
    drop(s_guard);
    (s_guard, s) = subscriber(&dir);
    for table in ["t", "k"] {
        assert_eq!(
            content(&mut s, table),
            content(&mut p, table),
            "{table} after the restart"
        );
    }
    ok(&mut p, "INSERT INTO t VALUES (100000, 'after')");
    ok(&mut p, "INSERT INTO k VALUES (100000, 'after')");
    for table in ["t", "k"] {
        let (want, got) = reconcile(&mut p, &mut s, table);
        assert_eq!(got, want, "{table}: streaming after the restart");
    }

    // a table added to the publication reaches the subscriber only at a
    // refresh, which copies its rows
    ok(&mut p, "CREATE TABLE u (id INT PRIMARY KEY, v TEXT)");
    ok(&mut s, "CREATE TABLE u (id INT PRIMARY KEY, v TEXT)");
    ok(
        &mut p,
        "INSERT INTO u SELECT g, 'u' || g FROM generate_series(1, 7) g",
    );
    ok(&mut p, "ALTER PUBLICATION pb ADD TABLE u");
    ok(&mut p, "INSERT INTO u VALUES (8, 'before refresh')");
    ok(&mut p, "INSERT INTO t VALUES (100001, 'marker')");
    let (want, got) = reconcile(&mut p, &mut s, "t");
    assert_eq!(got, want, "the stream has passed the write to u");
    assert_eq!(content(&mut s, "u"), "0/", "u is not subscribed yet");
    let writer = std::thread::spawn({
        let addr = p_addr.clone();
        move || {
            let mut w = connect(&addr);
            for i in 9..200 {
                ok(&mut w, &format!("INSERT INTO u VALUES ({i}, 'u{i}')"));
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    });
    std::thread::sleep(Duration::from_millis(50));
    ok(&mut s, "ALTER SUBSCRIPTION sb REFRESH PUBLICATION");
    // SIGKILL right after the refresh is answered: its copy is done
    // whole, or redone after the restart
    drop(s);
    drop(s_guard);
    let (_s_guard, mut s) = subscriber(&dir);
    writer.join().expect("writer");
    for table in ["u", "t", "k"] {
        let (want, got) = reconcile(&mut p, &mut s, table);
        assert_eq!(got, want, "{table} after the refresh");
    }
    assert!(
        content(&mut s, "u").starts_with("199/"),
        "u: 7 + 1 + 191 rows"
    );
}
