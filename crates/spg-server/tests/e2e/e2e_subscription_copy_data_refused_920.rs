//! 9.2.0 — `copy_data`, true unless written false (or `connect = false`),
//! makes PostgreSQL copy the rows a published table already has before it
//! streams changes. SPG has no initial copy: it accepted the default,
//! answered `CREATE SUBSCRIPTION`, and streamed from the publisher's
//! current position, so the rows written before the subscription never
//! arrived and nothing said so. Measured on PostgreSQL 18.6 with the same
//! steps: the default subscription holds 1,2,3,10,11, the one with
//! `copy_data = false` holds 10,11, and `REFRESH PUBLICATION` copies a
//! newly published table's rows. SPG now refuses a statement that would
//! copy, with SQLSTATE 0A000 and a hint naming `copy_data = false`.

use crate::common;
use crate::e2e_error_position_900::{PgMessage, field, query};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const MESSAGE: &str = "initial table copy (copy_data = true, the default) is not supported";

/// The error `sql` is refused with: `(SQLSTATE, message, hint)`.
fn refusal(s: &mut TcpStream, sql: &str) -> (String, String, String) {
    let msgs: Vec<PgMessage> = query(s, sql);
    let e = msgs
        .iter()
        .find(|m| m.ty == b'E')
        .unwrap_or_else(|| panic!("{sql}: answered instead of refusing"));
    (
        field(&e.body, b'C').unwrap_or_default(),
        field(&e.body, b'M').unwrap_or_default(),
        field(&e.body, b'H').unwrap_or_default(),
    )
}

/// Polls `sql` until it answers `want` or ten seconds pass.
fn eventually(s: &mut TcpStream, sql: &str, want: &[&str]) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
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
        "INSERT INTO t VALUES (1), (2), (3)",
        "INSERT INTO u VALUES (7)",
        "CREATE PUBLICATION pb FOR TABLE t",
        "CREATE PUBLICATION pu FOR TABLE u",
    ] {
        ok(&mut p, sql);
    }
    ok(&mut s, "CREATE TABLE t (id INT)");
    ok(&mut s, "CREATE TABLE u (id INT)");
    let repl = p_addrs.repl.expect("repl");
    let (host, port) = repl.split_once(':').expect("host:port");
    let head =
        format!("CREATE SUBSCRIPTION sb CONNECTION 'host={host} port={port}' PUBLICATION pb");

    let create_hint = "Pass copy_data = false to start from the publisher's current position; \
                       rows the publisher already has are not copied.";
    for with in [
        "",
        " WITH (copy_data = true)",
        " WITH (copy_data)",
        " WITH (enabled = false)",
    ] {
        let sql = format!("{head}{with}");
        assert_eq!(
            refusal(&mut s, &sql),
            ("0A000".into(), MESSAGE.into(), create_hint.into()),
            "{sql}"
        );
    }
    assert_eq!(
        ok(&mut s, "SELECT count(*) FROM pg_subscription"),
        vec!["0"],
        "a refused subscription is not recorded"
    );

    // copy_data = false starts at the publisher's position, as before
    ok(&mut s, &format!("{head} WITH (copy_data = false)"));
    std::thread::sleep(Duration::from_millis(500));
    ok(&mut p, "INSERT INTO t VALUES (10)");
    ok(&mut p, "INSERT INTO t VALUES (11)");
    let listing = "SELECT id FROM t ORDER BY id";
    assert_eq!(ok(&mut p, listing), vec!["1", "2", "3", "10", "11"]);
    assert_eq!(
        eventually(&mut s, listing, &["10", "11"]),
        vec!["10", "11"],
        "the subscriber holds what was written after it subscribed"
    );
    assert_eq!(
        ok(&mut s, "SELECT count(*) FROM t"),
        vec!["2"],
        "and none of the rows written before"
    );

    // a refresh would copy a newly published table's rows: refused the same way
    let alter_hint = "Pass copy_data = false, or refresh = false; rows the newly published \
                      tables already have are not copied.";
    let refresh_hint = "Pass copy_data = false; rows the newly published tables already have \
                        are not copied.";
    for (sql, hint) in [
        ("ALTER SUBSCRIPTION sb REFRESH PUBLICATION", refresh_hint),
        (
            "ALTER SUBSCRIPTION sb REFRESH PUBLICATION WITH (copy_data = true)",
            refresh_hint,
        ),
        ("ALTER SUBSCRIPTION sb ADD PUBLICATION pu", alter_hint),
        ("ALTER SUBSCRIPTION sb SET PUBLICATION pb, pu", alter_hint),
        (
            "ALTER SUBSCRIPTION sb SET PUBLICATION pb, pu WITH (refresh = true)",
            alter_hint,
        ),
    ] {
        assert_eq!(
            refusal(&mut s, sql),
            ("0A000".into(), MESSAGE.into(), hint.into()),
            "{sql}"
        );
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT array_to_string(subpublications, ',') FROM pg_subscription"
        ),
        vec!["pb"],
        "a refused ALTER changes nothing"
    );
    ok(
        &mut s,
        "ALTER SUBSCRIPTION sb REFRESH PUBLICATION WITH (copy_data = false)",
    );
    ok(
        &mut s,
        "ALTER SUBSCRIPTION sb ADD PUBLICATION pu WITH (copy_data = false)",
    );
    ok(
        &mut s,
        "ALTER SUBSCRIPTION sb DROP PUBLICATION pu WITH (refresh = false)",
    );
    ok(
        &mut s,
        "ALTER SUBSCRIPTION sb SET PUBLICATION pb WITH (refresh = false, copy_data = true)",
    );
    ok(&mut s, "DROP SUBSCRIPTION sb");

    // connect = false defaults copy_data to false, as PostgreSQL does
    ok(&mut s, &format!("{head} WITH (connect = false)"));
    ok(&mut s, "DROP SUBSCRIPTION sb");
}
