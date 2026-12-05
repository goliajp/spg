//! 9.2.0 — `copy_data`, true unless written false (or `connect = false`),
//! makes PostgreSQL copy the rows a published table already has before it
//! streams changes. SPG accepted the default and streamed from the
//! publisher's current position, so the rows written before the
//! subscription never arrived; it then refused the default instead. It now
//! copies. Measured on PostgreSQL 18.6 with the same steps: the default
//! subscription holds 1,2,3,10,11, the one with `copy_data = false` holds
//! 10,11, and a refresh (`ADD PUBLICATION`, `REFRESH PUBLICATION`) copies a
//! newly published table's rows. The option checks stay as PostgreSQL's.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, q, unique_dir};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// Polls `sql` until it answers `want` or twenty seconds pass.
fn eventually(s: &mut TcpStream, sql: &str, want: &[&str]) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut seen = ok(s, sql);
    while seen != want && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
        seen = ok(s, sql);
    }
    seen
}

#[test]
fn e2e_subscription_copy_data_refused_920() {
    let dir = unique_dir();
    let (p_raw, p_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("p.db"))
        .arg("-")
        .arg_path(&dir.join("p.wal"))
        .with_repl()
        .with_logical_wal()
        .with_pgwire()
        .spawn();
    let _p = common::ChildGuard(p_raw);
    let (s_raw, s_addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("s.db"))
        .arg("-")
        .arg_path(&dir.join("s.wal"))
        .with_pgwire()
        .spawn();
    let _s = common::ChildGuard(s_raw);
    let mut p = connect(&p_addrs.pgwire.expect("publisher pgwire"));
    let mut s = connect(&s_addrs.pgwire.expect("subscriber pgwire"));
    for sql in [
        "CREATE TABLE t (id INT)",
        "CREATE TABLE u (id INT)",
        "CREATE TABLE w (id INT)",
        "INSERT INTO t VALUES (1), (2), (3)",
        "INSERT INTO u VALUES (7)",
        "INSERT INTO w VALUES (1), (2)",
        "CREATE PUBLICATION pb FOR TABLE t",
        "CREATE PUBLICATION pu FOR TABLE u",
        "CREATE PUBLICATION pw FOR TABLE w",
    ] {
        ok(&mut p, sql);
    }
    for sql in ["CREATE TABLE t (id INT)", "CREATE TABLE u (id INT)"] {
        ok(&mut s, sql);
    }
    ok(&mut s, "CREATE TABLE w (id INT)");
    let repl = p_addrs.repl.expect("repl");
    let (host, port) = repl.split_once(':').expect("host:port");
    let conn = format!("CONNECTION 'host={host} port={port}'");

    // PostgreSQL's option checks
    assert_eq!(
        q(
            &mut s,
            &format!(
                "CREATE SUBSCRIPTION sx {conn} PUBLICATION pb WITH (connect = false, copy_data = true)"
            )
        ),
        Err("42601 connect = false and copy_data = true are mutually exclusive options".into())
    );
    assert_eq!(
        q(
            &mut s,
            &format!(
                "CREATE SUBSCRIPTION sx {conn} PUBLICATION pb WITH (copy_data = true, copy_data = false)"
            )
        ),
        Err("42601 conflicting or redundant options".into())
    );

    // copy_data = false starts at the publisher's position
    ok(
        &mut s,
        &format!("CREATE SUBSCRIPTION sb {conn} PUBLICATION pb WITH (copy_data = false)"),
    );
    std::thread::sleep(Duration::from_millis(500));
    ok(&mut p, "INSERT INTO t VALUES (10)");
    ok(&mut p, "INSERT INTO t VALUES (11)");
    let listing = "SELECT string_agg(id::text, ',' ORDER BY id) FROM t";
    assert_eq!(ok(&mut p, listing), vec!["1,2,3,10,11"]);
    assert_eq!(
        eventually(&mut s, listing, &["10,11"]),
        vec!["10,11"],
        "copy_data = false: only what was written after it subscribed"
    );

    // a refresh by ADD PUBLICATION copies the newly published table's rows
    assert_eq!(
        q(
            &mut s,
            "ALTER SUBSCRIPTION sb ADD PUBLICATION pu WITH (copy_data = true, copy_data = false)"
        ),
        Err("42601 conflicting or redundant options".into())
    );
    ok(&mut s, "ALTER SUBSCRIPTION sb ADD PUBLICATION pu");
    let u = "SELECT string_agg(id::text, ',' ORDER BY id) FROM u";
    assert_eq!(eventually(&mut s, u, &["7"]), vec!["7"], "u copied");
    ok(&mut p, "INSERT INTO u VALUES (8)");
    assert_eq!(eventually(&mut s, u, &["7,8"]), vec!["7,8"]);
    ok(
        &mut s,
        "ALTER SUBSCRIPTION sb REFRESH PUBLICATION WITH (copy_data = false)",
    );
    ok(
        &mut s,
        "ALTER SUBSCRIPTION sb SET PUBLICATION pb, pu WITH (refresh = false, copy_data = true)",
    );
    ok(&mut s, "ALTER SUBSCRIPTION sb DISABLE");
    assert_eq!(
        q(&mut s, "ALTER SUBSCRIPTION sb REFRESH PUBLICATION"),
        Err(
            "55000 ALTER SUBSCRIPTION ... REFRESH is not allowed for disabled subscriptions".into()
        )
    );
    ok(&mut s, "DROP SUBSCRIPTION sb");
    assert_eq!(ok(&mut s, listing), vec!["10,11"], "nothing copied twice");

    // the default copies the rows the table already has, then streams
    ok(
        &mut s,
        &format!("CREATE SUBSCRIPTION sw {conn} PUBLICATION pw"),
    );
    let w = "SELECT string_agg(id::text, ',' ORDER BY id) FROM w";
    assert_eq!(eventually(&mut s, w, &["1,2"]), vec!["1,2"], "w copied");
    ok(&mut p, "INSERT INTO w VALUES (3)");
    assert_eq!(eventually(&mut s, w, &["1,2,3"]), vec!["1,2,3"]);
    ok(&mut s, "DROP SUBSCRIPTION sw");

    // connect = false defaults copy_data to false, as PostgreSQL does
    ok(
        &mut s,
        &format!("CREATE SUBSCRIPTION sc {conn} PUBLICATION pb WITH (connect = false)"),
    );
    ok(&mut s, "DROP SUBSCRIPTION sc");
}
