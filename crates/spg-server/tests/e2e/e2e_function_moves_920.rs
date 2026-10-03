//! 9.2.0 — a function that moves to another schema or is renamed keeps
//! the triggers and aggregates that use it, and a user function's oid reads
//! as its name.
//!
//! A trigger named its function by name, and the name did not follow the
//! function: after `ALTER FUNCTION … RENAME` (or `SET SCHEMA`) the trigger
//! stopped firing without an error, and an aggregate whose state function
//! moved answered that the function did not exist. `oid::regproc` of a user
//! function printed the number. Expected values are PostgreSQL 18.6's for
//! the same statements.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn triggers_and_aggregates_follow_their_functions() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE SCHEMA s3",
        "CREATE TABLE t (n int)",
        "CREATE FUNCTION s.tf() RETURNS trigger LANGUAGE plpgsql AS \
         $$BEGIN NEW.n := NEW.n + 1; RETURN NEW; END$$",
        "CREATE TRIGGER tg BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION s.tf()",
        "ALTER FUNCTION s.tf() SET SCHEMA s3",
        "INSERT INTO t VALUES (1)",
        "ALTER FUNCTION s3.tf() RENAME TO tf2",
        "INSERT INTO t VALUES (10)",
        "CREATE FUNCTION s.acc(int, int) RETURNS int LANGUAGE sql AS 'SELECT $1 + $2'",
        "CREATE AGGREGATE s.mysum(int) (sfunc = s.acc, stype = int, initcond = '0')",
        "ALTER FUNCTION s.acc(int, int) SET SCHEMA s3",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(ok(&mut s, "SELECT n FROM t ORDER BY n"), ["2", "11"]);
    assert_eq!(
        one(
            &mut s,
            "SELECT tgfoid::regproc FROM pg_trigger WHERE tgname = 'tg'"
        ),
        "s3.tf2"
    );
    assert_eq!(
        one(&mut s, "SELECT s.mysum(x) FROM generate_series(1, 4) x"),
        "10"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT aggtransfn::regproc FROM pg_aggregate WHERE aggfnoid = 's.mysum'::regproc"
        ),
        "s3.acc"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_user_function_oid_reads_as_its_name() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s3",
        "CREATE FUNCTION s3.g() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION pg() RETURNS int LANGUAGE sql AS 'SELECT 1'",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT oid::regproc, proname FROM pg_proc WHERE proname IN ('g', 'pg') ORDER BY 2"
        ),
        ["s3.g|g", "pg|pg"]
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT (SELECT oid FROM pg_proc WHERE proname = 'g')::regproc"
        ),
        "s3.g"
    );
    assert_eq!(one(&mut s, "SELECT 's3.g'::regproc::oid::regproc"), "s3.g");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// `proargtypes` lists a user function's argument types, and an argument of
/// a user type in another schema, written qualified or found on the search
/// path, is accepted.
#[test]
fn a_function_lists_its_argument_types() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA x",
        "CREATE TYPE x.mood AS ENUM ('a')",
        "CREATE FUNCTION x.f(int) RETURNS int LANGUAGE sql AS 'SELECT $1'",
        "CREATE FUNCTION x.g(m x.mood, y text[], z numeric(10,2), w character varying) \
         RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "SET search_path = x, public",
        "CREATE FUNCTION g3(m mood) RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "RESET search_path",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT proname, proargtypes::text = CASE proname WHEN 'f' THEN '23' \
             WHEN 'g' THEN ('x.mood'::regtype::oid)::text || ' 1009 1700 1043' \
             ELSE ('x.mood'::regtype::oid)::text END, \
             pg_get_function_identity_arguments(oid) \
             FROM pg_proc WHERE proname IN ('f', 'g', 'g3') ORDER BY 1"
        ),
        [
            "f|t|integer",
            "g|t|m x.mood, y text[], z numeric, w character varying",
            "g3|t|m x.mood",
        ]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
