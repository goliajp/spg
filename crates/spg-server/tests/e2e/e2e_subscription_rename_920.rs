//! 9.2.0 — a subscribed table that is renamed or moved to another schema
//! keeps replicating. PostgreSQL 18.6 tracks a subscription's tables by
//! OID: after `ALTER TABLE t RENAME TO t2` and `ALTER TABLE u SET SCHEMA
//! other` on both sides, the publisher's writes to `t2` and `other.u`
//! reach the subscriber; when the publisher renames first, its writes wait
//! until the subscriber renames too and then arrive. SPG kept the
//! subscription's tables by name, so a renamed table's writes were left
//! out of the stream from then on, silently.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};
use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

const SCHEMA: [&str; 3] = [
    "CREATE SCHEMA other",
    "CREATE TABLE t (id INT PRIMARY KEY, v TEXT)",
    "CREATE TABLE u (id INT PRIMARY KEY, v TEXT)",
];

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

fn content(s: &mut TcpStream, table: &str) -> String {
    let sql = format!(
        "SELECT coalesce(string_agg(id::text || ':' || v, ',' ORDER BY id), '') FROM {table}"
    );
    ok(s, &sql).concat()
}

/// Polls until the subscriber's `table` holds `want`, or thirty seconds pass.
fn arrives(s: &mut TcpStream, table: &str, want: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut got = content(s, table);
    while got != want && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        got = content(s, table);
    }
    assert_eq!(got, want, "{table} on the subscriber");
}

#[test]
fn a_renamed_or_moved_table_keeps_replicating() {
    let dir = unique_dir();
    let (child, p_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .with_repl()
        .with_logical_wal()
        .with_pgwire()
        .spawn();
    let _p_guard = common::ChildGuard(child);
    let mut p = connect(&p_addrs.pgwire.expect("publisher pgwire"));
    let (s_guard, mut s) = subscriber(&dir);
    for sql in SCHEMA {
        ok(&mut p, sql);
        ok(&mut s, sql);
    }
    ok(&mut p, "INSERT INTO t VALUES (1, 'before')");
    ok(&mut p, "INSERT INTO u VALUES (1, 'before')");
    ok(&mut p, "CREATE PUBLICATION p FOR TABLE t, u");
    let repl = p_addrs.repl.expect("repl");
    let (host, port) = repl.split_once(':').expect("host:port");
    ok(
        &mut s,
        &format!("CREATE SUBSCRIPTION x CONNECTION 'host={host} port={port}' PUBLICATION p"),
    );
    arrives(&mut s, "t", "1:before");
    arrives(&mut s, "u", "1:before");

    // both sides, the subscriber first
    for sql in [
        "ALTER TABLE t RENAME TO t2",
        "ALTER TABLE u SET SCHEMA other",
    ] {
        ok(&mut s, sql);
        ok(&mut p, sql);
    }
    let listed = "SELECT string_agg(schemaname || '.' || tablename, ',' ORDER BY tablename) \
                  FROM pg_publication_tables";
    assert_eq!(
        ok(&mut p, listed).concat(),
        "public.t2,other.u",
        "the publication follows its tables"
    );
    ok(&mut p, "INSERT INTO t2 VALUES (2, 'after rename')");
    ok(&mut p, "INSERT INTO other.u VALUES (2, 'after set schema')");
    arrives(&mut s, "t2", "1:before,2:after rename");
    arrives(&mut s, "other.u", "1:before,2:after set schema");

    // the publisher first: its write waits for the subscriber's rename
    ok(&mut p, "ALTER TABLE t2 RENAME TO t3");
    ok(&mut p, "INSERT INTO t3 VALUES (3, 'pub renamed first')");
    std::thread::sleep(Duration::from_secs(1));
    ok(&mut s, "ALTER TABLE t2 RENAME TO t3");
    arrives(&mut s, "t3", "1:before,2:after rename,3:pub renamed first");

    // a new stream, after a restart of the subscriber
    drop(s);
    drop(s_guard);
    let (_s_guard, mut s) = subscriber(&dir);
    ok(&mut p, "INSERT INTO t3 VALUES (4, 'after restart')");
    ok(&mut p, "INSERT INTO other.u VALUES (3, 'after restart')");
    arrives(
        &mut s,
        "t3",
        "1:before,2:after rename,3:pub renamed first,4:after restart",
    );
    arrives(
        &mut s,
        "other.u",
        "1:before,2:after set schema,3:after restart",
    );
}
