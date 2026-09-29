//! 9.2.0 — a comment stays with the object it is on.
//!
//! Comments were held by `"<kind>:<name>"`: a renamed table lost its
//! comment and the next table made under the old name took it over, a
//! renamed view or type lost it, overloads of a function shared one, a
//! type's, domain's and function's were never read back, and
//! `COMMENT ON MATERIALIZED VIEW` did nothing. Expected values are
//! PostgreSQL 18.6's for the same statements. The upgrade cases open
//! databases 9.1.0 and 9.0.4 wrote (`xtests/upgrade-fixtures/comments`).

use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};
use std::net::TcpStream;
use std::path::Path;

fn one(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

#[test]
fn a_comment_follows_its_object_through_a_rename() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE TABLE t (a int)",
        "COMMENT ON TABLE t IS 'c-t'",
        "COMMENT ON COLUMN t.a IS 'c-ta'",
        "ALTER TABLE t RENAME TO u",
        "ALTER TABLE u RENAME COLUMN a TO b",
        "CREATE TABLE t (a int)",
        "CREATE VIEW v AS SELECT 1 AS x",
        "COMMENT ON VIEW v IS 'c-v'",
        "ALTER VIEW v RENAME TO w",
        "CREATE TYPE mood AS ENUM ('a')",
        "COMMENT ON TYPE mood IS 'c-mood'",
        "ALTER TYPE mood RENAME TO mood2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT concat_ws('|', obj_description('u'::regclass), col_description('u'::regclass, 1), \
             coalesce(obj_description('t'::regclass), '-'), coalesce(col_description('t'::regclass, 1), '-'), \
             obj_description('w'::regclass), obj_description('mood2'::regtype, 'pg_type'))"
        ),
        "c-t|c-ta|-|-|c-v|c-mood"
    );
    child.kill().unwrap();
}

#[test]
fn every_kind_is_read_back_and_goes_with_its_object() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE TYPE s1.feel AS ENUM ('x')",
        "CREATE DOMAIN dd AS int",
        "CREATE TYPE ct AS (a int)",
        "COMMENT ON TYPE s1.feel IS 'c-feel'",
        "COMMENT ON DOMAIN dd IS 'c-dd'",
        "COMMENT ON TYPE ct IS 'c-ct'",
        "COMMENT ON TYPE int4 IS 'c-int4'",
        "CREATE MATERIALIZED VIEW mv AS SELECT 1 AS x",
        "COMMENT ON MATERIALIZED VIEW mv IS 'c-mv'",
        "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION f(text) RETURNS int LANGUAGE sql AS 'SELECT 2'",
        "COMMENT ON FUNCTION f(int) IS 'c-fint'",
        "SET search_path = s1, public",
        "COMMENT ON TYPE feel IS 'c-feel2'",
        "RESET search_path",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT concat_ws('|', obj_description('s1.feel'::regtype, 'pg_type'), \
             obj_description('dd'::regtype, 'pg_type'), obj_description('ct'::regtype, 'pg_type'), \
             obj_description('int4'::regtype, 'pg_type'), obj_description('mv'::regclass), \
             obj_description('f(int)'::regprocedure, 'pg_proc'), \
             coalesce(obj_description('f(text)'::regprocedure, 'pg_proc'), '-'))"
        ),
        "c-feel2|c-dd|c-ct|c-int4|c-mv|c-fint|-"
    );
    for sql in [
        "DROP TYPE s1.feel",
        "CREATE TYPE s1.feel AS ENUM ('y')",
        "DROP DOMAIN dd",
        "DROP MATERIALIZED VIEW mv",
        "DROP FUNCTION f(int)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT coalesce(obj_description('s1.feel'::regtype, 'pg_type'), '-') || '/' || \
             (SELECT count(*) FROM pg_description WHERE description LIKE 'c-%')"
        ),
        "-/2"
    );
    child.kill().unwrap();
}

pub(crate) fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

#[test]
fn comments_an_older_release_made_are_read_back() {
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../xtests/upgrade-fixtures/comments");
    let q = "SELECT concat_ws('|', obj_description('t'::regclass), col_description('t'::regclass, 1), \
             obj_description('v'::regclass), obj_description('ti'::regclass), \
             obj_description('mood'::regtype, 'pg_type'), obj_description('f'::regproc, 'pg_proc'), \
             (SELECT count(*) FROM pg_description WHERE description LIKE 'c-%'))";
    for case in ["910-checkpoint", "910-wal", "904-checkpoint", "904-wal"] {
        let dir = unique_dir();
        copy_dir(&fixtures.join(case), &dir);
        let (mut child, addr) = spawn(&dir);
        let mut s = connect(&addr);
        assert_eq!(one(&mut s, q), "c-t|c-ta|c-v|c-ti|c-mood|c-f|7", "{case}");
        // numbered as that release reported them, log alone or not
        assert_eq!(
            one(
                &mut s,
                "SELECT 't'::regclass::oid || ',' || 'mood'::regtype::oid"
            ),
            "16384,50001",
            "{case}"
        );
        // and they stay with their objects from here on
        ok(&mut s, "ALTER TABLE t RENAME TO u");
        ok(&mut s, "CREATE TABLE t (a int)");
        ok(&mut s, "CHECKPOINT");
        child.kill().unwrap();
        child.wait().unwrap();
        let (mut child, addr) = spawn(&dir);
        let mut s = connect(&addr);
        assert_eq!(
            one(
                &mut s,
                "SELECT concat_ws('|', obj_description('u'::regclass), coalesce(obj_description('t'::regclass), '-'))"
            ),
            "c-t|-",
            "{case}"
        );
        child.kill().unwrap();
    }
}

/// 9.0.4 wrote an image, then took more comments into its log: recovery
/// makes those on the numbers the image's objects are given at load, and
/// the upgrade then gives every object the number 9.0.4 reported.
#[test]
fn comments_recovered_on_an_older_image_move_with_its_renumbering() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/comments/904-mixed");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(
        one(
            &mut s,
            "SELECT concat_ws('|', obj_description('t0'::regclass), obj_description('t2'::regclass), \
             col_description('t2'::regclass, 1), obj_description('mood'::regtype, 'pg_type'), \
             't2'::regclass::oid, (SELECT count(*) FROM pg_description WHERE description LIKE 'c-%'))"
        ),
        "c-t0|c-t2|c-t2a|c-mood|16385|4"
    );
    child.kill().unwrap();
}
