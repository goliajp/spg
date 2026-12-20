//! 9.2.0 — REFRESH MATERIALIZED VIEW in a PostgreSQL session stores no
//! record holding a MySQL zero date, on each of its three paths. A refused
//! incremental REFRESH sends the view to a full one: it had already taken
//! the view's buffered changes, so the next REFRESH applied only the later
//! ones and the view lacked rows for good. And a buffered change that
//! raises is older than the base's rows, which decide instead: recovery and
//! a follower, which buffer what the log replays, then answer the same.

use crate::e2e_mysqlwire_query::exec_ok;
use crate::e2e_postgresql_zero_dates_replay_920::{caught_up, crash_and_restart, pair, read};
use crate::e2e_table_locks_920::{ok, q, unique_dir};

const IDS: &str = "SELECT id FROM mv ORDER BY id";
const BY_TEN: &str = "SELECT id FROM mq ORDER BY id";

fn refused(pg: &mut std::net::TcpStream, sql: &str) {
    let e = q(pg, sql).expect_err(sql);
    assert!(e.starts_with("22008 MySQL zero date"), "{sql}: {e}");
}

/// `mv` over `z`, which holds row 1 only (the pair's row 2 is deleted
/// before the view is made).
fn made(pg: &mut std::net::TcpStream, my: &mut std::net::TcpStream, body: &str) {
    exec_ok(my, "DELETE FROM z WHERE id = 2");
    ok(pg, &format!("CREATE MATERIALIZED VIEW mv AS {body}"));
}

#[test]
fn a_full_refresh_stores_no_zero_date_record() {
    for body in [
        // kept up to date from z: its full refresh scans z itself
        "SELECT id, z AS r FROM z",
        // not kept up to date: its full refresh runs the query
        "SELECT id, z AS r FROM z ORDER BY id",
    ] {
        let dir = unique_dir();
        let mut p = pair(&dir);
        made(&mut p.pg, &mut p.my, body);
        exec_ok(
            &mut p.my,
            "INSERT INTO z VALUES (2, '0000-00-00'), (3, '2020-01-03')",
        );
        let e = q(&mut p.pg, "REFRESH MATERIALIZED VIEW mv").expect_err(body);
        assert!(e.starts_with("22008 MySQL zero date"), "{body}: {e}");
        assert_eq!(ok(&mut p.pg, IDS), ["1"], "{body}");
    }
}

#[test]
fn a_refused_incremental_refresh_loses_no_row() {
    let dir = unique_dir();
    let mut p = pair(&dir);
    made(&mut p.pg, &mut p.my, "SELECT id, z AS r FROM z");
    ok(&mut p.pg, "CREATE TABLE b (id int PRIMARY KEY)");
    ok(&mut p.pg, "INSERT INTO b VALUES (1)");
    ok(
        &mut p.pg,
        "CREATE MATERIALIZED VIEW mq AS SELECT id, 10 / id AS q FROM b",
    );
    for v in ["mv", "mq"] {
        ok(&mut p.pg, &format!("REFRESH MATERIALIZED VIEW {v}"));
    }
    exec_ok(
        &mut p.my,
        "INSERT INTO z VALUES (2, '0000-00-00'), (3, '2020-01-03')",
    );
    refused(&mut p.pg, "REFRESH MATERIALIZED VIEW mv");
    assert_eq!(ok(&mut p.pg, IDS), ["1"]);
    exec_ok(&mut p.my, "INSERT INTO z VALUES (4, '2020-01-04')");
    refused(&mut p.pg, "REFRESH MATERIALIZED VIEW mv");
    assert_eq!(ok(&mut p.pg, IDS), ["1"]);
    exec_ok(&mut p.my, "DELETE FROM z WHERE id = 2");
    ok(&mut p.pg, "REFRESH MATERIALIZED VIEW mv");
    assert_eq!(ok(&mut p.pg, IDS), ["1", "3", "4"]);
    // an evaluation error of the same kind
    ok(&mut p.pg, "INSERT INTO b VALUES (0), (5)");
    let e = q(&mut p.pg, "REFRESH MATERIALIZED VIEW mq").expect_err("10 / 0");
    assert!(e.starts_with("22012"), "{e}");
    ok(&mut p.pg, "DELETE FROM b WHERE id = 0");
    ok(&mut p.pg, "INSERT INTO b VALUES (6)");
    ok(&mut p.pg, "REFRESH MATERIALIZED VIEW mq");
    assert_eq!(ok(&mut p.pg, BY_TEN), ["1", "5", "6"]);
    // the follower goes on after these
    ok(&mut p.pg, "CREATE TABLE after (id int)");
    let up = caught_up(&dir);
    let follower = [IDS, BY_TEN, "SELECT count(*) FROM after"].map(|sql| read(&p.follower_pg, sql));
    let mut pg = crash_and_restart(&dir, &mut p, "CREATE MATERIALIZED VIEW mv");
    let recovery = [IDS, BY_TEN].map(|sql| ok(&mut pg, sql).join(" "));
    assert_eq!(
        (up, follower, recovery),
        (
            true,
            ["1 3 4", "1 5 6", "0"].map(String::from),
            ["1 3 4", "1 5 6"].map(String::from)
        )
    );
}

/// A zero-date row deleted before any REFRESH saw it is no answer of one.
#[test]
fn a_zero_date_deleted_before_the_refresh_is_not_refused() {
    let dir = unique_dir();
    let mut p = pair(&dir);
    made(&mut p.pg, &mut p.my, "SELECT id, z AS r FROM z");
    ok(&mut p.pg, "REFRESH MATERIALIZED VIEW mv");
    exec_ok(
        &mut p.my,
        "INSERT INTO z VALUES (2, '0000-00-00'), (3, '2020-01-03')",
    );
    exec_ok(&mut p.my, "DELETE FROM z WHERE id = 2");
    ok(&mut p.pg, "REFRESH MATERIALIZED VIEW mv");
    assert_eq!(ok(&mut p.pg, IDS), ["1", "3"]);
}
