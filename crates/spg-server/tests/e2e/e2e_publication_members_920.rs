//! 9.2.0 — a publication keeps the tables and schemas it lists, with each
//! table's column list and row filter, across restarts (the WAL replayed,
//! and from a checkpoint), as PostgreSQL 18.6 lists them; a subscriber
//! receives the tables of a schema a publication lists, and one asking
//! for a publication with a row filter is refused rather than sent rows
//! the filter would leave out.

use std::net::TcpStream;
use std::time::{Duration, Instant};

use crate::common;
use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_replication_filter::{
    CATCHUP_TIMEOUT, READ_TIMEOUT, exec_ok, select_int, spawn_publisher, spawn_subscriber,
    unique_tmpdir,
};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn publication_members_come_back_after_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "SET client_min_messages = error",
        "CREATE SCHEMA sa",
        "CREATE TABLE sa.t (a int PRIMARY KEY, b text)",
        "CREATE TABLE t (a int)",
        "CREATE TABLE gone (a int)",
        "SET search_path = sa",
        "CREATE PUBLICATION p FOR TABLE t (a) WHERE (a > 5), public.gone WITH (publish = 'insert')",
        "RESET search_path",
        "CREATE PUBLICATION q FOR TABLES IN SCHEMA sa",
        "ALTER PUBLICATION q ADD TABLE t",
        "ALTER TABLE sa.t RENAME COLUMN a TO aa",
        "DROP TABLE gone",
        "ALTER PUBLICATION p SET (publish_via_partition_root)",
    ] {
        ok(&mut s, sql);
    }
    let check = |s: &mut TcpStream| {
        assert_eq!(
            one(
                s,
                "SELECT pubname, schemaname, tablename, attnames::text, rowfilter \
                 FROM pg_publication_tables ORDER BY 1, 2, 3"
            ),
            "p|sa|t|{aa}|(aa > 5),q|public|t|{a}|NULL,q|sa|t|{aa,b}|NULL"
        );
        assert_eq!(
            one(
                s,
                "SELECT pubname, pubinsert, pubupdate, pubviaroot FROM pg_publication ORDER BY 1"
            ),
            "p|t|f|t,q|t|t|f"
        );
    };
    let mut child = across_restarts(&dir, child, check);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_subscriber_gets_a_listed_schema_and_not_a_filtered_table() {
    let dir_p = unique_tmpdir("pubm");
    let dir_s = unique_tmpdir("subm");
    let (pub_raw, pub_addrs) = spawn_publisher(&dir_p.join("p.db"), &dir_p.join("p.wal"));
    let _pub_guard = common::ChildGuard(pub_raw);
    let mut publisher = common::connect_to(&pub_addrs.native);
    publisher.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    let repl_addr = pub_addrs.repl.as_ref().unwrap().clone();
    let deadline = Instant::now() + Duration::from_secs(3);
    while TcpStream::connect(&repl_addr).is_err() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    let tables = [
        "CREATE SCHEMA sa",
        "CREATE TABLE sa.t (id INT NOT NULL)",
        "CREATE TABLE other (id INT NOT NULL)",
        "CREATE TABLE f (id INT NOT NULL)",
    ];
    for sql in tables {
        exec_ok(&mut publisher, sql);
    }
    exec_ok(
        &mut publisher,
        "CREATE PUBLICATION by_schema FOR TABLES IN SCHEMA sa",
    );
    exec_ok(
        &mut publisher,
        "CREATE PUBLICATION filtered FOR TABLE f WHERE (id > 0)",
    );

    let (sub_raw, sub_addrs) = spawn_subscriber(&dir_s.join("s.db"), &dir_s.join("s.wal"));
    let _sub_guard = common::ChildGuard(sub_raw);
    let mut subscriber = common::connect_to(&sub_addrs.native);
    subscriber.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    for sql in tables {
        exec_ok(&mut subscriber, sql);
    }
    let (host, port) = repl_addr.split_once(':').unwrap();
    for (name, publication) in [("s1", "by_schema"), ("s2", "filtered")] {
        exec_ok(
            &mut subscriber,
            &format!(
                "CREATE SUBSCRIPTION {name} CONNECTION 'host={host} port={port}' \
                 PUBLICATION {publication} WITH (copy_data = false)"
            ),
        );
    }
    std::thread::sleep(Duration::from_millis(500));
    for i in 1..=3 {
        for t in ["sa.t", "other", "f"] {
            exec_ok(&mut publisher, &format!("INSERT INTO {t} VALUES ({i})"));
        }
    }
    let deadline = Instant::now() + CATCHUP_TIMEOUT;
    while select_int(&mut subscriber, "SELECT count(*) FROM sa.t") < 3 {
        assert!(Instant::now() < deadline, "sa.t never reached 3 rows");
        std::thread::sleep(Duration::from_millis(100));
    }
    // the schema's table arrived; give the refused stream the same time
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(select_int(&mut subscriber, "SELECT count(*) FROM other"), 0);
    assert_eq!(select_int(&mut subscriber, "SELECT count(*) FROM f"), 0);
}

/// The caret under a refused row filter is at the node refused, a
/// column the table has not included.
#[test]
fn a_refused_row_filter_is_positioned_at_its_node() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t1 (a int PRIMARY KEY, c int)");
    for (sql, at, code) in [
        (
            "CREATE PUBLICATION x FOR TABLE t1 WHERE (c > 1 AND nosuch = 1)",
            "nosuch",
            "42703",
        ),
        (
            "CREATE PUBLICATION x FOR TABLE t1 WHERE (a > 1 AND now() > '2020-01-01')",
            "now",
            "0A000",
        ),
    ] {
        let (got_code, _, position) = refused(&mut s, sql);
        assert_eq!(got_code, code, "{sql}");
        let want = sql.find(at).map(|i| (i + 1).to_string());
        assert_eq!(position, want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
