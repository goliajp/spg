//! 9.2.0 — a published partitioned table reaches its subscribers whole.
//! PostgreSQL 18.6 replicates writes through the parent and writes made
//! directly to a partition alike, for `FOR TABLE parent` with and without
//! `publish_via_partition_root` and for `FOR ALL TABLES`: each subscriber
//! ends with the publisher's rows, in the same partitions. A subscription
//! receives the leaf partitions (or, through the root, the parent), and a
//! write through the parent names the parent, so the stream has to match
//! a write to its subscribed tables by partition family.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};
use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

const SCHEMA: [&str; 3] = [
    "CREATE TABLE m (id INT PRIMARY KEY, v TEXT) PARTITION BY RANGE (id)",
    "CREATE TABLE m1 PARTITION OF m FOR VALUES FROM (0) TO (100)",
    "CREATE TABLE m2 PARTITION OF m FOR VALUES FROM (100) TO (200)",
];

fn server(dir: &Path, name: &str, publisher: bool) -> (common::ChildGuard, common::ServerAddrs) {
    let mut b = common::ServerBuilder::new()
        .arg_path(&dir.join(format!("{name}.db")))
        .arg("-")
        .arg_path(&dir.join(format!("{name}.wal")));
    if publisher {
        b = b.with_repl().with_logical_wal();
    }
    let (child, addrs) = b.with_pgwire().spawn();
    (common::ChildGuard(child), addrs)
}

/// Each partition's rows, in key order.
fn content(s: &mut TcpStream) -> String {
    ["m1", "m2"]
        .map(|t| {
            let sql = format!(
                "SELECT '{t}=' || coalesce(string_agg(id::text || ':' || v, ',' ORDER BY id), '') FROM {t}"
            );
            ok(s, &sql).concat()
        })
        .join(" ")
}

#[test]
fn a_partitioned_table_reaches_every_kind_of_subscription() {
    let dir = unique_dir();
    let (_p, p_addrs) = server(&dir, "p", true);
    let mut p = connect(&p_addrs.pgwire.expect("publisher pgwire"));
    for sql in SCHEMA {
        ok(&mut p, sql);
    }
    ok(&mut p, "INSERT INTO m VALUES (1, 'a'), (150, 'b')");
    ok(&mut p, "CREATE PUBLICATION p0 FOR TABLE m");
    ok(
        &mut p,
        "CREATE PUBLICATION p1 FOR TABLE m WITH (publish_via_partition_root = true)",
    );
    ok(&mut p, "CREATE PUBLICATION pa FOR ALL TABLES");
    let repl = p_addrs.repl.expect("repl");
    let (host, port) = repl.split_once(':').expect("host:port");

    let mut subs = Vec::new();
    for publication in ["p0", "p1", "pa"] {
        let (guard, addrs) = server(&dir, &format!("s_{publication}"), false);
        let mut s = connect(&addrs.pgwire.expect("subscriber pgwire"));
        for sql in SCHEMA {
            ok(&mut s, sql);
        }
        ok(
            &mut s,
            &format!(
                "CREATE SUBSCRIPTION x_{publication} CONNECTION 'host={host} port={port}' \
                 PUBLICATION {publication}"
            ),
        );
        subs.push((publication, guard, s));
    }

    for sql in [
        "INSERT INTO m VALUES (2, 'via parent'), (160, 'via parent')",
        "INSERT INTO m2 VALUES (170, 'into leaf')",
        "INSERT INTO m1 VALUES (3, 'into leaf')",
        "UPDATE m SET v = v || '+u' WHERE id IN (1, 160)",
        "UPDATE m2 SET v = v || '+leaf' WHERE id = 170",
        "DELETE FROM m WHERE id = 2",
        "DELETE FROM m2 WHERE id = 150",
        "BEGIN",
        "INSERT INTO m VALUES (4, 'tx parent')",
        "INSERT INTO m2 VALUES (180, 'tx leaf')",
        "UPDATE m SET v = v || '+tx' WHERE id = 3",
        "COMMIT",
    ] {
        ok(&mut p, sql);
    }
    let want = content(&mut p);
    assert_eq!(
        want,
        "m1=1:a+u,3:into leaf+tx,4:tx parent \
         m2=160:via parent+u,170:into leaf+leaf,180:tx leaf",
        "the publisher, as PostgreSQL 18.6 leaves it"
    );
    for (publication, _guard, s) in &mut subs {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut got = content(s);
        while got != want && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
            got = content(s);
        }
        assert_eq!(got, want, "the subscriber of {publication}");
    }
}
