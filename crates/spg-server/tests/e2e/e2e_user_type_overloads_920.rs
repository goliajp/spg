//! 9.2.0 — a call between overloads that differ only in a user type.
//!
//! An enum's or a domain's value carries no type, and SPG chose an
//! overload by the values alone: with `h(s1.mood)` and `h(mood)` both
//! defined, every call of either refused with `function h(text) does not
//! exist`. PostgreSQL 18.6 resolves by the types the arguments are
//! declared as, a cast's target or a column's type. Expected values are
//! PostgreSQL 18.6's for the same statements; each is read again after
//! the server is killed, and after a checkpoint and another kill.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn an_overload_is_chosen_by_the_user_type_its_argument_is_declared_as() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE TYPE mood AS ENUM ('a', 'b')",
        "CREATE TYPE s1.mood AS ENUM ('a', 'b')",
        "CREATE DOMAIN pd AS int CHECK (VALUE > 0)",
        "CREATE FUNCTION h(x s1.mood) RETURNS text LANGUAGE sql AS $$ SELECT 's1' $$",
        "CREATE FUNCTION h(x mood) RETURNS text LANGUAGE sql AS $$ SELECT 'public' $$",
        "CREATE FUNCTION h(x pd) RETURNS text LANGUAGE sql AS $$ SELECT 'pd' $$",
        "CREATE FUNCTION h(x int) RETURNS text LANGUAGE sql AS $$ SELECT 'int' $$",
        "CREATE TABLE t (m s1.mood, n mood, p pd)",
        "INSERT INTO t VALUES ('b', 'a', 3)",
        "CREATE VIEW vh AS SELECT h(m) AS a, h(n) AS b FROM t",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, "SELECT h('a'::s1.mood)"), "s1");
        assert_eq!(one(s, "SELECT h('a'::mood)"), "public");
        assert_eq!(one(s, "SELECT h('a'::public.mood)"), "public");
        assert_eq!(one(s, "SELECT public.h('b'::s1.mood)"), "s1");
        assert_eq!(one(s, "SELECT h(5)"), "int");
        assert_eq!(one(s, "SELECT h(5::pd)"), "pd");
        assert_eq!(one(s, "SELECT h(m), h(n), h(p) FROM t"), "s1|public|pd");
        assert_eq!(one(s, "SELECT * FROM vh"), "s1|public");
        assert_eq!(one(s, "SELECT h(x) FROM (SELECT m AS x FROM t) q"), "s1");
        assert_eq!(one(s, "SELECT h(m) FROM t WHERE h(n) = 'public'"), "s1");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

/// An untyped string argument prefers a string parameter; with several
/// overloads and none taking strings, PostgreSQL 18.6 cannot choose.
#[test]
fn an_untyped_string_between_several_overloads_is_not_unique() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE TYPE mood AS ENUM ('a', 'b')",
        "CREATE TYPE s1.mood AS ENUM ('a', 'b')",
        "CREATE FUNCTION h(x s1.mood) RETURNS text LANGUAGE sql AS $$ SELECT 's1' $$",
        "CREATE FUNCTION h(x mood) RETURNS text LANGUAGE sql AS $$ SELECT 'public' $$",
        "CREATE FUNCTION m2(x int) RETURNS text LANGUAGE sql AS $$ SELECT 'int' $$",
        "CREATE FUNCTION m2(x bigint) RETURNS text LANGUAGE sql AS $$ SELECT 'bigint' $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, shown) in [("SELECT h('a')", "h"), ("SELECT m2('5')", "m2")] {
        let (msg, _) = err_detail(&mut s, sql);
        assert_eq!(
            msg,
            format!("42725 function {shown}(unknown) is not unique")
        );
    }
    ok(
        &mut s,
        "CREATE FUNCTION h(x text) RETURNS text LANGUAGE sql AS $$ SELECT 'text' $$",
    );
    assert_eq!(one(&mut s, "SELECT h('a')"), "text");
    // a built-in of the name takes strings, so it answers the call
    ok(
        &mut s,
        "CREATE FUNCTION lower(x int) RETURNS text LANGUAGE sql AS $$ SELECT 'int' $$",
    );
    ok(
        &mut s,
        "CREATE FUNCTION lower(x bigint) RETURNS text LANGUAGE sql AS $$ SELECT 'bigint' $$",
    );
    assert_eq!(one(&mut s, "SELECT lower('A')"), "a");
    child.kill().unwrap();
    child.wait().unwrap();
}
