//! 9.2.0 — with `public` left off the search path, a bare name does not
//! reach it.
//!
//! `public`'s objects are keyed by their bare name, and a lookup that
//! found nothing on the path fell back to that key, so `SET search_path TO
//! s2` still read, wrote and numbered `public`'s tables, views and
//! sequences. Expected values are PostgreSQL 18.6's for the same
//! statements.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_path_without_public_does_not_reach_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE TABLE px (a int)",
        "INSERT INTO px VALUES (20)",
        "CREATE VIEW pv AS SELECT 1 AS a",
        "CREATE SEQUENCE pq",
        "SET search_path TO s2",
    ] {
        ok(&mut s, sql);
    }
    for (sql, name) in [
        ("SELECT * FROM px", "px"),
        ("SELECT * FROM pv", "pv"),
        ("SELECT nextval('pq')", "pq"),
        ("SELECT 'px'::regclass", "px"),
        ("INSERT INTO px VALUES (1)", "px"),
    ] {
        let want = format!("42P01 relation \"{name}\" does not exist");
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        ("SELECT to_regclass('pv') IS NULL", "t"),
        ("WITH px AS (SELECT 5 AS a) SELECT * FROM px", "5"),
        ("SELECT * FROM public.px", "20"),
        ("SELECT nextval('public.pq')", "1"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
