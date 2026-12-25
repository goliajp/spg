//! 9.2.0 — what a session writes after a block that called a function with
//! `SET search_path = own` goes to the session's own schema, and is there
//! after a kill -9 and a restart. The function's path used to stay in the
//! session when its body was the first to change a setting in the block,
//! so those rows went to `own`. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::unique_dir;

const RUN: &[(&str, &str)] = &[
    ("CREATE SCHEMA sess", ""),
    ("CREATE SCHEMA own", ""),
    ("CREATE TABLE sess.t (v text)", ""),
    ("CREATE TABLE own.t (v text)", ""),
    ("CREATE TABLE sess.k (v text PRIMARY KEY)", ""),
    ("CREATE TABLE own.k (v text PRIMARY KEY)", ""),
    (
        "CREATE FUNCTION sess.writes(x text) RETURNS int LANGUAGE plpgsql SECURITY DEFINER \
         SET search_path = own AS $$ BEGIN SET lock_timeout = '3s'; \
         INSERT INTO t VALUES (x); INSERT INTO k VALUES (x); RETURN 1; END $$",
        "",
    ),
    ("SET search_path = sess", ""),
    ("BEGIN", ""),
    ("SELECT sess.writes('function, kept')", "1"),
    ("INSERT INTO t VALUES ('in the block')", ""),
    ("INSERT INTO k VALUES ('in the block')", ""),
    ("COMMIT", ""),
    ("SHOW search_path", "sess"),
    ("SHOW lock_timeout", "3s"),
    ("INSERT INTO t VALUES ('after COMMIT')", ""),
    ("INSERT INTO k VALUES ('after COMMIT')", ""),
    ("RESET lock_timeout", ""),
    ("BEGIN", ""),
    ("SELECT sess.writes('function, undone')", "1"),
    ("ROLLBACK", ""),
    ("SHOW search_path", "sess"),
    ("SHOW lock_timeout", "0"),
    ("INSERT INTO t VALUES ('after ROLLBACK')", ""),
    ("INSERT INTO k VALUES ('after ROLLBACK')", ""),
];

const SESSION: &str = "after COMMIT\nafter ROLLBACK\nin the block";

const STAYED: &[(&str, &str)] = &[
    ("SELECT v FROM sess.t ORDER BY v", SESSION),
    ("SELECT v FROM sess.k ORDER BY v", SESSION),
    ("SELECT v FROM own.t ORDER BY v", "function, kept"),
    ("SELECT v FROM own.k ORDER BY v", "function, kept"),
];

#[test]
fn a_write_after_the_block_stays_in_the_sessions_schema() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    check(&mut s, RUN);
    let mut child = across_restarts(&dir, child, |s| check(s, STAYED));
    child.kill().unwrap();
    child.wait().unwrap();
}
