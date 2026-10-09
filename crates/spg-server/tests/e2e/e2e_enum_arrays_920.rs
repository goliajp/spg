//! 9.2.0 — an array of an enum compares and sorts by the enum's
//! declaration order, and its elements are of the enum.
//!
//! `ORDER BY` an enum array, `<` between two, `max()` over one and a
//! comparison with an array literal all went by the labels' spelling,
//! so with `ENUM ('sad', 'ok', 'happy')` `{ok} < {happy}` was false and
//! rows came back in the wrong order, silently; `pg_typeof(ms[1])` said
//! `text`; and an array column of a domain over an enum refused every
//! insert. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn enum_arrays_follow_the_declaration_order() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')",
        "CREATE TABLE em (id int, m mood, ms mood[])",
        "INSERT INTO em VALUES (1, 'happy', '{happy}'), (2, 'ok', '{ok,sad}'), \
         (3, 'sad', '{sad,happy}')",
        "CREATE DOMAIN dmood AS mood",
        "CREATE TABLE dm (d dmood[])",
        "INSERT INTO dm VALUES ('{happy}'), ('{sad}')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT id FROM em ORDER BY ms", &["3", "2", "1"][..]),
        ("SELECT id FROM em ORDER BY ms DESC", &["1", "2", "3"]),
        (
            "SELECT id FROM em WHERE ms > '{ok}' ORDER BY id",
            &["1", "2"],
        ),
        (
            "SELECT id FROM em WHERE '{ok}' < ms ORDER BY id",
            &["1", "2"],
        ),
        (
            "SELECT ARRAY['ok']::mood[] < ARRAY['happy']::mood[]",
            &["t"],
        ),
        (
            "SELECT ARRAY['happy','sad']::mood[] = ARRAY['happy','sad']::mood[], \
             ARRAY['sad']::mood[] < ARRAY['sad','sad']::mood[]",
            &["t|t"],
        ),
        ("SELECT max(ms)::text FROM em", &["{happy}"]),
        (
            "SELECT pg_typeof(ms[1])::text, ms[1] < 'happy' FROM em WHERE id = 2",
            &["mood|t"],
        ),
        (
            "SELECT d::text AS x FROM dm ORDER BY d",
            &["{sad}", "{happy}"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
