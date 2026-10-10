//! 9.2.0 — a column that does not exist is answered with PostgreSQL's
//! HINT naming the columns it was probably meant to be: within three
//! edits and fewer than half of the written name's bytes, a qualifier's
//! own distance to each table added, two equal ones named together and
//! three or more not at all. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_misspelt_column_is_answered_with_a_hint() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE lj (id int, val int, name text)");
    ok(&mut s, "CREATE TABLE lk (id int, vals int)");
    let one = |n: &str| format!("Perhaps you meant to reference the column \"{n}\".");
    let two = |a: &str, b: &str| {
        format!("Perhaps you meant to reference the column \"{a}\" or the column \"{b}\".")
    };
    for (sql, hint) in [
        ("SELECT nme FROM lj", Some(one("lj.name"))),
        ("SELECT x.nme FROM lj x", Some(one("x.name"))),
        ("SELECT 1 FROM lj WHERE nme = 'a'", Some(one("lj.name"))),
        ("SELECT 1 FROM lj ORDER BY naem", Some(one("lj.name"))),
        ("SELECT \"Name\" FROM lj", Some(one("lj.name"))),
        ("SELECT vl FROM lj, lk", Some(one("lj.val"))),
        ("SELECT val1 FROM lj, lk", Some(two("lj.val", "lk.vals"))),
        ("SELECT lj.vals FROM lj, lk", Some(two("lj.val", "lk.vals"))),
        (
            "SELECT q.nam FROM lj, (SELECT 1 nme) q",
            Some(one("lj.name")),
        ),
        ("SELECT ctid FROM (SELECT * FROM lj) x", Some(one("x.id"))),
        ("SELECT nme FROM lk, lj old", Some(one("old.name"))),
        (
            "SELECT abcd FROM (SELECT 1 abce, 2 abcf) x",
            Some(two("x.abce", "x.abcf")),
        ),
        ("SELECT éax FROM (SELECT 1 ébz) z", Some(one("z.ébz"))),
        (
            "SELECT abcdefgh FROM (SELECT 1 abcdexyz) z",
            Some(one("z.abcdexyz")),
        ),
        ("SELECT nosuch FROM lj", None),
        ("SELECT na FROM lj", None),
        ("SELECT \"NAME\" FROM lj", None),
        ("SELECT x.ctd FROM lj x", None),
        ("SELECT ix FROM lj, lk, (SELECT 1 id) m", None),
        ("SELECT abcdefgh FROM (SELECT 1 abcdwxyz) z", None),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42703"), "{sql}");
        assert_eq!(field(&e.body, b'H'), hint, "{sql}");
        assert!(field(&e.body, b'P').is_some(), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
