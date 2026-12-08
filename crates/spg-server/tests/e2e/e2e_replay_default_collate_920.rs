//! A COLLATE after a DEFAULT in a log 9.1.0 wrote replays as 9.1.0 read
//! it: part of the default, the column or domain left on the collation it
//! had. A statement written here reads it as PostgreSQL 18.6 does, as the
//! column's own. The fixture is the log the published 9.1.0 server left
//! when killed after these statements, before any checkpoint:
//!
//! ```text
//!   CREATE TABLE d1 (id int, a text DEFAULT 'x' COLLATE "C")
//!   CREATE TABLE d2 (id int, a text COLLATE "C" DEFAULT 'x' COLLATE "POSIX")
//!   CREATE TABLE d4 (id int)
//!   ALTER TABLE d4 ADD COLUMN a text DEFAULT 'y' COLLATE "C"
//!   CREATE DOMAIN dm AS text DEFAULT 'z' COLLATE "C"
//!   CREATE DOMAIN dm2 AS text COLLATE "C" DEFAULT 'z' COLLATE "POSIX"
//!   CREATE TABLE d5 (id int, a dm, b dm2)
//!   INSERT INTO d1 (id) VALUES (1)          and d2, d4, d5 alike
//!   INSERT INTO d1 VALUES (2, 'a'), (3, 'B') and d2, d4, d5 alike
//! ```
//!
//! 9.1.0 then answered: d1.a, d4.a and d5.a on the database collation
//! (en_US: `a,B,x`), d2.a on "C" (`B,a,x`).

use std::path::Path;

use crate::common::ChildGuard;
use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn sorted(t: &str, c: &str) -> String {
    format!("SELECT string_agg({c}, ',' ORDER BY {c}) FROM {t}")
}

#[test]
fn a_collate_after_a_default_replays_as_9_1_0_read_it() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-default-collate");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    assert_eq!(one(&mut s, &sorted("d1", "a")), "a,B,x");
    assert_eq!(one(&mut s, &sorted("d2", "a")), "B,a,x");
    assert_eq!(one(&mut s, &sorted("d4", "a")), "a,B,y");
    assert_eq!(one(&mut s, &sorted("d5", "a")), "a,B,z");
    assert_eq!(
        ok(
            &mut s,
            "SELECT c.relname, a.attname, co.collname FROM pg_attribute a \
             JOIN pg_class c ON c.oid = a.attrelid \
             LEFT JOIN pg_collation co ON co.oid = a.attcollation \
             WHERE c.relname IN ('d1', 'd2', 'd4') AND a.attname = 'a' ORDER BY 1"
        ),
        ["d1|a|default", "d2|a|C", "d4|a|default"]
    );
    assert_eq!(
        one(&mut s, "SELECT string_agg(b, ',' ORDER BY id) FROM d5"),
        "z,a,B"
    );
    // a statement this release writes takes the COLLATE as the column's
    ok(
        &mut s,
        "CREATE TABLE n1 (id int, a text DEFAULT 'x' COLLATE \"C\")",
    );
    ok(&mut s, "INSERT INTO n1 VALUES (1, 'a'), (2, 'B')");
    assert_eq!(one(&mut s, &sorted("n1", "a")), "B,a");
}
