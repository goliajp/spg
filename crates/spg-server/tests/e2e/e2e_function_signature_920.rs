//! 9.2.0 — a function is named by its signature the way PostgreSQL names
//! it.
//!
//! DROP, COMMENT, ALTER and GRANT read a signature without an array's
//! brackets or a type's schema, so on 9.1.0 `DROP FUNCTION g(int[])`
//! dropped `g(int)` and `REVOKE … ON FUNCTION f(int[])` revoked `f(int)`'s
//! privilege; `h(s1.mood)` and `h(mood)`, `f(text)` and `f(varchar)` could
//! not both exist; an OUT argument counted as an input; and a function
//! with OUT arguments could not leave RETURNS out. Expected values are
//! PostgreSQL 18.6's for the same statements.

use crate::e2e_comments_920::copy_dir;
use crate::e2e_table_locks_920::{connect, ok, q, spawn, unique_dir};
use std::net::TcpStream;
use std::path::Path;

fn one(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

fn server() -> (std::process::Child, TcpStream) {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    (child, connect(&addr))
}

#[test]
fn a_signature_names_one_overload() {
    let (mut child, mut s) = server();
    for sql in [
        "CREATE ROLE r1",
        "CREATE FUNCTION g(int) RETURNS text LANGUAGE sql AS 'SELECT ''int'''",
        "CREATE FUNCTION g(int[]) RETURNS text LANGUAGE sql AS 'SELECT ''int[]'''",
        "COMMENT ON FUNCTION g(integer[]) IS 'c-garr'",
        "ALTER FUNCTION g(int[]) OWNER TO r1",
        "REVOKE EXECUTE ON FUNCTION g(int[]) FROM PUBLIC",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(concat_ws(':', pg_get_userbyid(p.proowner), p.proacl::text, \
             obj_description(p.oid, 'pg_proc')), ' ; ' ORDER BY pg_get_userbyid(p.proowner)) \
             FROM pg_proc p WHERE p.proname = 'g'"
        ),
        "bench ; r1:{r1=X/r1}:c-garr"
    );
    ok(&mut s, "ALTER FUNCTION g(int) RENAME TO g2");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(proname || '/' || pg_get_userbyid(proowner), ',' ORDER BY proname) \
             FROM pg_proc WHERE proname IN ('g', 'g2')"
        ),
        "g/r1,g2/bench"
    );
    ok(&mut s, "DROP FUNCTION g(integer[])");
    assert_eq!(one(&mut s, "SELECT g2(1)"), "int");
    assert_eq!(
        one(&mut s, "SELECT count(*) FROM pg_proc WHERE proname = 'g'"),
        "0"
    );
    child.kill().unwrap();
}

#[test]
fn types_postgresql_tells_apart_make_two_functions() {
    let (mut child, mut s) = server();
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE TYPE s1.mood AS ENUM ('a')",
        "CREATE TYPE mood AS ENUM ('b')",
        "CREATE FUNCTION h(s1.mood) RETURNS text LANGUAGE sql AS 'SELECT ''s1'''",
        "CREATE FUNCTION h(mood) RETURNS text LANGUAGE sql AS 'SELECT ''public'''",
        "CREATE FUNCTION tv(text) RETURNS text LANGUAGE sql AS 'SELECT ''text'''",
        "CREATE FUNCTION tv(varchar) RETURNS text LANGUAGE sql AS 'SELECT ''varchar'''",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_proc WHERE proname IN ('h', 'tv')"
        ),
        "4"
    );
    ok(&mut s, "DROP FUNCTION h(s1.mood)");
    assert_eq!(one(&mut s, "SELECT h('b'::mood)"), "public");
    ok(&mut s, "DROP FUNCTION tv(varchar)");
    assert_eq!(one(&mut s, "SELECT tv('x'::text)"), "text");
    // a bare type name is the one the search path reaches, when the
    // function is made and when it is named
    ok(&mut s, "SET search_path = s1, public");
    ok(
        &mut s,
        "CREATE FUNCTION w(mood) RETURNS text LANGUAGE sql AS 'SELECT 1'",
    );
    ok(&mut s, "RESET search_path");
    assert_eq!(
        q(&mut s, "DROP FUNCTION w(mood)").unwrap_err(),
        "42883 function w(mood) does not exist"
    );
    ok(&mut s, "SET search_path = s1, public");
    ok(&mut s, "DROP FUNCTION w(mood)");
    child.kill().unwrap();
}

#[test]
fn a_signature_naming_nothing_is_refused_in_postgresqls_words() {
    let (mut child, mut s) = server();
    for (sql, want) in [
        (
            "DROP FUNCTION f(int, notype[])",
            "42704 type \"notype[]\" does not exist",
        ),
        (
            "DROP FUNCTION f(nosch.ty)",
            "3F000 schema \"nosch\" does not exist",
        ),
        (
            "DROP FUNCTION nosch.f(int)",
            "3F000 schema \"nosch\" does not exist",
        ),
        (
            "COMMENT ON FUNCTION f(nosch.ty) IS 'x'",
            "3F000 schema \"nosch\" does not exist",
        ),
        (
            "ALTER FUNCTION f(notype[]) RENAME TO x",
            "42704 type \"notype[]\" does not exist",
        ),
        (
            "GRANT EXECUTE ON FUNCTION f(notype) TO PUBLIC",
            "42704 type \"notype\" does not exist",
        ),
    ] {
        assert_eq!(q(&mut s, sql).unwrap_err(), want, "{sql}");
    }
    // IF EXISTS skips them
    ok(&mut s, "DROP FUNCTION IF EXISTS f(int, notype[])");
    ok(&mut s, "DROP FUNCTION IF EXISTS f(nosch.ty)");
    child.kill().unwrap();
}

#[test]
fn out_arguments_are_the_result_not_the_signature() {
    let (mut child, mut s) = server();
    ok(
        &mut s,
        "CREATE FUNCTION k(a varchar(10), OUT b int) LANGUAGE sql AS 'SELECT 1'",
    );
    assert_eq!(one(&mut s, "SELECT k('x')"), "1");
    ok(&mut s, "DROP FUNCTION k(varchar)");
    assert_eq!(
        one(&mut s, "SELECT count(*) FROM pg_proc WHERE proname = 'k'"),
        "0"
    );
    child.kill().unwrap();
}

/// A database 9.1.0 or 9.0.4 wrote keeps every function's number, owner,
/// privileges and comment — as that release reported them, including the
/// grant 9.1.0 put on `f(integer)` when `f(int[])` was named.
#[test]
fn functions_an_older_release_made_keep_their_numbers() {
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../xtests/upgrade-fixtures/functions");
    for case in ["910-checkpoint", "904-checkpoint"] {
        let dir = unique_dir();
        copy_dir(&fixtures.join(case), &dir);
        let (mut child, addr) = spawn(&dir);
        let mut s = connect(&addr);
        assert_eq!(
            one(
                &mut s,
                "SELECT string_agg(concat_ws(':', p.oid, p.proname || '(' || \
                 pg_get_function_identity_arguments(p.oid) || ')', p.proacl::text, \
                 obj_description(p.oid, 'pg_proc')), ' ; ' ORDER BY p.oid) \
                 FROM pg_proc p WHERE p.proname IN ('f', 'v', 'n')"
            ),
            "400001:f(double precision):c-ffloat ; \
             400002:f(integer):{postgres=X/postgres,r1=X/postgres} ; \
             400003:f(integer[]) ; 400004:n(bigint) ; 400005:n(integer) ; \
             400006:v(character varying):c-v",
            "{case}"
        );
        assert_eq!(
            one(
                &mut s,
                "SELECT f(ARRAY[1]) || f(1.5::float8) || v('x') || n(1) || n(10000000000)"
            ),
            "int[]float8varcharintbigint",
            "{case}"
        );
        // the privilege PUBLIC lost there, asked of a role that is no
        // superuser, as the trust login is
        ok(&mut s, "CREATE ROLE nobody_much");
        ok(&mut s, "SET ROLE nobody_much");
        assert_eq!(
            q(&mut s, "SELECT f(1)").unwrap_err(),
            "42501 permission denied for function f",
            "{case}"
        );
        child.kill().unwrap();
    }
}

/// A database 9.1.0 never checkpointed is only its log. Its functions
/// keep the numbers 9.1.0 gave them; the log is replayed as the
/// statements say, so the privilege lands on `f(int[])` this time, and
/// the log holds no role, so recovery's is the grantor.
#[test]
fn functions_an_older_release_logged_keep_their_numbers() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/functions/910-wal");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(concat_ws(':', p.oid, p.proname || '(' || \
             pg_get_function_identity_arguments(p.oid) || ')', p.proacl::text, \
             obj_description(p.oid, 'pg_proc')), ' ; ' ORDER BY p.oid) \
             FROM pg_proc p WHERE p.proname IN ('f', 'v', 'n')"
        ),
        "400001:f(double precision):c-ffloat ; 400002:f(integer) ; \
         400003:f(integer[]):{admin=X/admin,r1=X/admin} ; 400004:n(bigint) ; \
         400005:n(integer) ; 400006:v(character varying):c-v"
    );
    child.kill().unwrap();
}
