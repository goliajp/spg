//! 9.2.0 — a bare type name is looked up along the search path with
//! `pg_catalog` where the path lists it, as PostgreSQL 18.6 does: first
//! only when the path does not list it.
//!
//! With a user type `s.text` and `search_path = s, pg_catalog, public`,
//! SPG read `text` as the built-in type in casts, column types, function
//! argument and result types and domain bases. A function whose body
//! cast to `text` then did not depend on `s.text`: `DROP TYPE s.text`
//! went through where PostgreSQL refuses it, CASCADE left the function
//! behind, and `pg_get_function_sqlbody` printed `'a'::text`. Expected
//! values are PostgreSQL 18.6's for the same statements.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{across_restarts, err, one, reconnect, start};
use crate::e2e_error_position_900::{read_until_ready, send_msg};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};
use crate::e2e_timestamp_column_precision_920::answered;

#[test]
fn a_bare_type_name_reaches_a_user_type_listed_before_pg_catalog() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TYPE s.text AS ENUM ('a')",
        "CREATE TYPE s.int4 AS ENUM ('i')",
        "CREATE TYPE s.date AS ENUM ('d')",
        // pg_catalog is searched first when the path does not list it
        "SET search_path = s, public",
        "CREATE FUNCTION public.g0() RETURNS boolean LANGUAGE sql RETURN 'b'::text IS NOT NULL",
        "CREATE TABLE public.t0 (c text, d text[])",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT 'b'::text, CAST('b' AS text), '{b}'::text[], '5'::int4, \
             date '2020-01-02'"
        ),
        "b|b|{b}|5|2020-01-02"
    );
    // the same text is read again once the path changes, not answered from the plan cache
    assert_eq!(one(&mut s, "SELECT 'b'::text"), "b");
    ok(&mut s, "SET search_path = s, pg_catalog, public");
    for sql in [
        "SELECT 'b'::text",
        "SELECT CAST('b' AS text)",
        "SELECT '{b}'::text[]",
    ] {
        // PostgreSQL names the enum `text` here, as the path shows it; only
        // the type the cast reached is checked
        let e = err(&mut s, sql);
        assert!(
            e.starts_with("22P02 invalid input value for enum ") && e.ends_with(": \"b\""),
            "{sql}: {e}"
        );
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT 'a'::text, CAST('a' AS text), '{a}'::text[], 'i'::int4, '7'::integer"
        ),
        "a|a|{a}|i|7"
    );
    ok(&mut s, "SET search_path = s, public");
    assert_eq!(one(&mut s, "SELECT 'b'::text"), "b");
    // a statement the extended protocol parses goes through the session's plan cache; the
    // cast is refused at Parse, as PostgreSQL refuses it
    let run = |s: &mut TcpStream| {
        send_msg(s, b'P', b"\0SELECT 'e'::text\0\0\0");
        send_msg(s, b'B', b"\0\0\0\0\0\0\0\0");
        send_msg(s, b'E', b"\0\0\0\0\0");
        send_msg(s, b'S', &[]);
        answered(&read_until_ready(s))
    };
    assert_eq!(run(&mut s), ["COMPLETE SELECT 1"]);
    ok(&mut s, "SET search_path = s, pg_catalog, public");
    let got = run(&mut s);
    assert!(
        got.len() == 1 && got[0].starts_with("ERROR 22P02 invalid input value for enum "),
        "{got:?}"
    );
    ok(&mut s, "SET search_path = s, public");
    ok(&mut s, "BEGIN");
    assert_eq!(one(&mut s, "SELECT 'c'::text"), "c");
    ok(&mut s, "SET search_path = s, pg_catalog, public");
    let e = err(&mut s, "SELECT 'c'::text");
    assert!(e.starts_with("22P02 invalid input value for enum "), "{e}");
    ok(&mut s, "ROLLBACK");
    ok(&mut s, "SET search_path = s, pg_catalog, public");
    assert_eq!(
        one(&mut s, "SELECT 'b'::pg_catalog.text, '5'::pg_catalog.int4"),
        "b|5"
    );
    // a typed literal names its type the same way
    assert_eq!(one(&mut s, "SELECT date 'd', text 'a'"), "d|a");
    for sql in [
        "CREATE FUNCTION public.f5() RETURNS boolean LANGUAGE sql RETURN 'a'::text IS NOT NULL",
        "CREATE FUNCTION public.f6() RETURNS boolean LANGUAGE sql \
         RETURN 'b'::pg_catalog.text IS NOT NULL",
        "CREATE FUNCTION public.fa(x text) RETURNS text LANGUAGE sql RETURN x",
        "CREATE FUNCTION public.fb(x text[]) RETURNS int LANGUAGE sql RETURN cardinality(x)",
        "CREATE TABLE public.t1 (c text, d text[], e integer, f int4, g int4[])",
        "CREATE DOMAIN public.dm AS text",
        "RESET search_path",
    ] {
        ok(&mut s, sql);
    }
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(
                s,
                "SELECT pg_get_function_sqlbody('public.f5'::regproc), \
                 pg_get_function_sqlbody('public.f6'::regproc), \
                 pg_get_function_sqlbody('public.g0'::regproc)"
            ),
            "RETURN ('a'::s.text IS NOT NULL)|RETURN ('b'::text IS NOT NULL)|\
             RETURN ('b'::text IS NOT NULL)"
        );
        assert_eq!(
            one(
                s,
                "SELECT pg_get_function_arguments('public.fa'::regproc), \
                 pg_get_function_result('public.fa'::regproc), \
                 pg_get_function_arguments('public.fb'::regproc)"
            ),
            "x s.text|s.text|x s.text[]"
        );
        let columns = |s: &mut _, t: &str| {
            ok(
                s,
                &format!(
                    "SELECT attname, format_type(atttypid, atttypmod) FROM pg_attribute \
                     WHERE attrelid = 'public.{t}'::regclass AND attnum > 0 ORDER BY attnum"
                ),
            )
        };
        assert_eq!(
            columns(s, "t1"),
            [
                "c|s.text",
                "d|s.text[]",
                "e|integer",
                "f|s.int4",
                "g|s.int4[]"
            ]
        );
        assert_eq!(columns(s, "t0"), ["c|text", "d|text[]"]);
        assert_eq!(
            one(
                s,
                "SELECT format_type(typbasetype, NULL) FROM pg_type \
                 WHERE oid = 'public.dm'::regtype"
            ),
            "s.text"
        );
        assert_eq!(one(s, "SELECT public.fa('a'), public.fb('{a}')"), "a|1");
        // pg_dump's empty path searches pg_catalog first
        ok(s, "SET search_path = ''");
        assert_eq!(
            one(s, "SELECT pg_get_function_sqlbody('public.f5'::regproc)"),
            "RETURN ('a'::s.text IS NOT NULL)"
        );
        assert_eq!(one(s, "SELECT 'b'::text"), "b");
        ok(s, "RESET search_path");
    });
    let mut s = reconnect(&dir);
    // the signature names the type the path reaches, as its argument did
    assert_eq!(
        err(&mut s, "DROP FUNCTION fa(text)"),
        "42883 function fa(text) does not exist"
    );
    ok(&mut s, "SET search_path = s, pg_catalog, public");
    ok(&mut s, "DROP FUNCTION public.fa(text)");
    ok(&mut s, "RESET search_path");
    let (msg, detail) = err_detail(&mut s, "DROP TYPE s.text");
    assert_eq!(
        msg,
        "2BP01 cannot drop type s.text because other objects depend on it"
    );
    for line in [
        "function fb(s.text[]) depends on type s.text[]",
        "column d of table t1 depends on type s.text[]",
        "function f5() depends on type s.text",
        "column c of table t1 depends on type s.text",
        "type dm depends on type s.text",
    ] {
        assert!(detail.lines().any(|l| l == line), "{line} in {detail}");
    }
    assert_eq!(detail.lines().count(), 5, "{detail}");
    ok(&mut s, "DROP TYPE s.text CASCADE");
    assert_eq!(
        ok(
            &mut s,
            "SELECT proname FROM pg_proc WHERE proname IN ('f5', 'f6', 'fb', 'g0') ORDER BY 1"
        ),
        ["f6", "g0"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT attname FROM pg_attribute WHERE attrelid = 'public.t1'::regclass \
             AND attnum > 0 AND NOT attisdropped ORDER BY attnum"
        ),
        ["e", "f", "g"]
    );
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
}

/// `"$user"` on the path is the role in effect, and a path `set_config`
/// sets binds a column's type as one `SET` sets, after a crash too.
#[test]
fn the_role_schema_and_a_set_config_path_shadow_a_built_in_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE alice",
        "CREATE SCHEMA alice AUTHORIZATION alice",
        "CREATE TYPE alice.text AS ENUM ('a')",
        "SET ROLE alice",
        "SET search_path = \"$user\", pg_catalog, public",
    ] {
        ok(&mut s, sql);
    }
    let e = err(&mut s, "SELECT 'b'::text");
    assert!(e.starts_with("22P02 invalid input value for enum "), "{e}");
    assert_eq!(one(&mut s, "SELECT 'a'::text"), "a");
    ok(&mut s, "RESET ROLE");
    assert_eq!(one(&mut s, "SELECT 'b'::text"), "b");
    for sql in [
        "RESET search_path",
        "CREATE SCHEMA s",
        "CREATE TYPE s.text AS ENUM ('a')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT set_config('search_path', 's, pg_catalog', false)"
        ),
        "s, pg_catalog"
    );
    ok(&mut s, "CREATE TABLE public.t (c text)");
    ok(&mut s, "RESET search_path");
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(
                s,
                "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
                 WHERE attrelid = 'public.t'::regclass AND attname = 'c'"
            ),
            "s.text"
        );
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A path set before the user type exists reads the type tables again
/// after each change to them: a create, a drop, a rolled-back create, a
/// create another connection commits, and a rename.
#[test]
fn a_path_set_first_follows_each_change_to_the_type_tables() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    // PostgreSQL says `enum text`, SPG `enum s.text`; only the type the cast reached is checked
    let refused = |e: String| {
        assert!(
            e.starts_with("22P02 invalid input value for enum ") && e.ends_with(": \"b\""),
            "{e}"
        );
    };
    ok(&mut s, "CREATE SCHEMA s");
    ok(&mut s, "SET search_path = s, pg_catalog, public");
    assert_eq!(one(&mut s, "SELECT 'b'::text"), "b");
    ok(&mut s, "CREATE TYPE s.text AS ENUM ('a')");
    refused(err(&mut s, "SELECT 'b'::text"));
    ok(&mut s, "DROP TYPE s.text");
    assert_eq!(one(&mut s, "SELECT 'b'::text"), "b");
    ok(&mut s, "BEGIN");
    ok(&mut s, "CREATE TYPE s.text AS ENUM ('a')");
    ok(&mut s, "ROLLBACK");
    assert_eq!(one(&mut s, "SELECT 'b'::text"), "b");
    let mut other = reconnect(&dir);
    ok(&mut other, "CREATE TYPE s.text AS ENUM ('a')");
    refused(err(&mut s, "SELECT 'b'::text"));
    ok(&mut s, "ALTER TYPE s.text RENAME TO t2");
    assert_eq!(one(&mut s, "SELECT 'b'::text"), "b");
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
}
