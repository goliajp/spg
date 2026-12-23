//! The owner of each view a write goes through needs the right on what the
//! view writes into, and in 9.1.0 that depended on the statement. No release
//! logged these shapes, so the statements are appended to a log of 9.1.0.

use std::path::PathBuf;

use super::start_refuses;
use crate::common::append_to_wal;
use crate::e2e_drop_column_920::start;
use crate::e2e_replay_older_release_log_920::{log_910, sql_record};
use crate::e2e_table_locks_920::ok;

/// A log of 9.1.0 with `objects` and `write` after it, `s` leading the path at
/// the write.
fn log_with(objects: &[&str], write: &str) -> PathBuf {
    let dir = log_910();
    let made = [
        "CREATE ROLE r",
        "CREATE SCHEMA s",
        "GRANT USAGE ON SCHEMA s TO r",
    ];
    let last = ["SET search_path = s, public", write];
    let statements = made.iter().chain(objects).chain(&last);
    for sql in statements {
        append_to_wal(&dir.join("d.wal"), &sql_record(sql));
    }
    dir
}

#[test]
fn an_older_update_is_checked_down_publics_views() {
    let objects = [
        "CREATE TABLE t_b (a int, b text)",
        "CREATE VIEW w1 AS SELECT a, b FROM t_b",
        "CREATE VIEW v AS SELECT a, b FROM w1",
        "CREATE TABLE s.w1 (a int, b text)",
        "GRANT UPDATE ON s.w1 TO r",
        "ALTER VIEW w1 OWNER TO r",
        "ALTER VIEW v OWNER TO r",
    ];
    let dir = log_with(&objects, "UPDATE v SET b = 'y'");
    start_refuses(&dir, "permission denied for table t_b");
}

#[test]
fn an_older_update_opens_with_rights_on_the_base_it_writes() {
    let objects = [
        "CREATE TABLE t_b (a int, b text)",
        "INSERT INTO t_b VALUES (1, 'x')",
        "CREATE VIEW w1 AS SELECT a, b FROM t_b",
        "CREATE VIEW v AS SELECT a, b FROM w1",
        "CREATE TABLE s.w1 (a int, b text)",
        "GRANT UPDATE ON t_b TO r",
        "ALTER VIEW w1 OWNER TO r",
        "ALTER VIEW v OWNER TO r",
    ];
    let dir = log_with(&objects, "UPDATE v SET b = 'y'");
    let (mut child, mut s) = start(&dir);
    assert_eq!(ok(&mut s, "SELECT a, b FROM public.t_b"), ["1|y"]);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_older_insert_select_is_checked_on_the_second_table() {
    let objects = [
        "CREATE TABLE y_b (a int, b text)",
        "CREATE VIEW y2 AS SELECT a, b FROM y_b",
        "CREATE VIEW y1 AS SELECT a, b FROM y2",
        "CREATE VIEW y AS SELECT a, b FROM y1",
        "CREATE TABLE s.y1 (a int, b text)",
        "CREATE TABLE s.y2 (a int, b text)",
        "GRANT INSERT ON s.y1 TO r",
        "ALTER VIEW y2 OWNER TO r",
        "ALTER VIEW y1 OWNER TO r",
        "ALTER VIEW y OWNER TO r",
    ];
    let dir = log_with(&objects, "INSERT INTO y SELECT 1, 'q'");
    start_refuses(&dir, "permission denied for table y2");
}

#[test]
fn an_older_insert_select_below_a_written_public_view_opens() {
    let objects = [
        "CREATE TABLE y_b (a int, b text)",
        "CREATE VIEW y2 AS SELECT a, b FROM y_b",
        "CREATE VIEW y1 AS SELECT a, b FROM y2",
        "CREATE VIEW y AS SELECT a, b FROM public.y1",
        "CREATE TABLE s.y1 (a int, b text)",
        "CREATE TABLE s.y2 (a int, b text)",
        "GRANT INSERT ON y_b TO r",
        "GRANT INSERT ON s.y2 TO r",
        "ALTER VIEW y2 OWNER TO r",
        "ALTER VIEW y1 OWNER TO r",
        "ALTER VIEW y OWNER TO r",
    ];
    let dir = log_with(&objects, "INSERT INTO y SELECT 1, 'q'");
    let (mut child, mut s) = start(&dir);
    assert_eq!(ok(&mut s, "SELECT a, b FROM s.y2"), ["1|q"]);
    for empty in ["s.y1", "public.y_b"] {
        assert_eq!(ok(&mut s, &format!("SELECT count(*) FROM {empty}")), ["0"]);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
