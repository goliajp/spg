//! 9.2.0 — `DROP FUNCTION` refuses while a domain's DEFAULT calls the
//! function, and CASCADE drops the whole domain with the columns and
//! routines using it, as on PostgreSQL, where the domain's type depends on
//! the function. SPG dropped the function and left the domain's default
//! calling a function that was gone. A user's `public.lower(text)`, which
//! the built-in `lower(text)` hides on the path, is named with its schema.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

fn refused(f: &str) -> String {
    format!("2BP01 cannot drop function {f} because other objects depend on it")
}

fn cascade(lines: &[&str]) -> Vec<(String, String)> {
    let told: Vec<String> = lines
        .iter()
        .map(|l| format!("drop cascades to {l}"))
        .collect();
    vec![(
        format!("drop cascades to {} other objects", lines.len()),
        told.join("\n"),
    )]
}

#[test]
fn a_domain_default_holds_its_function() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION public.f() RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT 7'",
        "CREATE DOMAIN public.dp AS int DEFAULT f()",
        // a domain over another keeps its DEFAULT, and depends on the function itself
        "CREATE DOMAIN public.dc AS dp",
        "CREATE TABLE t (id int, a dc, b dp)",
        "CREATE VIEW v AS SELECT id, a FROM t",
        "INSERT INTO t (id) VALUES (1)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT * FROM t"), "1|7|7");
    assert_eq!(
        one(
            &mut s,
            "SELECT t.typname FROM pg_depend d JOIN pg_type t ON t.oid = d.objid \
             WHERE d.classid = 'pg_type'::regclass AND d.refobjid = 'f()'::regprocedure \
             AND d.deptype = 'n' ORDER BY 1"
        ),
        "dc,dp"
    );
    let detail = "type dp depends on function f()\n\
                  column b of table t depends on type dp\n\
                  type dc depends on function f()\n\
                  column a of table t depends on type dc\n\
                  view v depends on column a of table t";
    for sql in ["DROP FUNCTION f()", "DROP FUNCTION f() RESTRICT"] {
        assert_eq!(
            err_detail(&mut s, sql),
            (refused("f()"), detail.into()),
            "{sql}"
        );
    }
    assert_eq!(one(&mut s, "SELECT * FROM t"), "1|7|7");
    assert_eq!(
        notices(&mut s, "DROP FUNCTION f() CASCADE"),
        cascade(&[
            "type dp",
            "column b of table t",
            "type dc",
            "column a of table t",
            "view v"
        ])
    );
    let gone = "SELECT count(*) FROM pg_type WHERE typname IN ('dp', 'dc')";
    assert_eq!(one(&mut s, gone), "0");
    assert_eq!(
        one(&mut s, "SELECT count(*) FROM pg_class WHERE relname = 'v'"),
        "0"
    );
    assert_eq!(one(&mut s, "SELECT * FROM t"), "1");
    let _ = child.kill();
}

#[test]
fn a_domain_default_and_a_column_default_are_both_listed() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION public.g() RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT 9'",
        "CREATE DOMAIN public.d2 AS int DEFAULT g()",
        "CREATE TABLE t2 (a int DEFAULT g(), b d2)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err_detail(&mut s, "DROP FUNCTION g()"),
        (
            refused("g()"),
            "type d2 depends on function g()\n\
             column b of table t2 depends on type d2\n\
             default value for column a of table t2 depends on function g()"
                .into()
        )
    );
    assert_eq!(
        notices(&mut s, "DROP FUNCTION g() CASCADE"),
        cascade(&[
            "type d2",
            "column b of table t2",
            "default value for column a of table t2"
        ])
    );
    assert_eq!(
        one(&mut s, "SELECT count(*) FROM pg_type WHERE typname = 'd2'"),
        "0"
    );
    ok(&mut s, "INSERT INTO t2 DEFAULT VALUES");
    assert_eq!(one(&mut s, "SELECT * FROM t2"), "NULL");
    let _ = child.kill();
}

#[test]
fn the_domain_goes_once_with_its_check_and_its_users() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE FUNCTION public.h() RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT 1'",
        // the CHECK is the domain's own: only the domain is listed
        "CREATE DOMAIN s.d4 AS int DEFAULT h() CHECK (VALUE <> h() + 100)",
        "CREATE FUNCTION public.k() RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT 9'",
        "CREATE DOMAIN public.kd AS int DEFAULT k()",
        "CREATE FUNCTION public.usek(kd) RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION public.m() RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT 8'",
        "CREATE DOMAIN public.ep AS int",
        "CREATE DOMAIN public.ec AS ep DEFAULT m()",
        "CREATE TABLE u (a ep, b ec)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err_detail(&mut s, "DROP FUNCTION h()"),
        (refused("h()"), "type s.d4 depends on function h()".into())
    );
    assert_eq!(
        notices(&mut s, "DROP FUNCTION h() CASCADE"),
        vec![("drop cascades to type s.d4".into(), String::new())]
    );
    assert_eq!(
        err_detail(&mut s, "DROP FUNCTION k()"),
        (
            refused("k()"),
            "type kd depends on function k()\n\
             function usek(kd) depends on type kd"
                .into()
        )
    );
    assert_eq!(
        notices(&mut s, "DROP FUNCTION k() CASCADE"),
        cascade(&["type kd", "function usek(kd)"])
    );
    // the domain under one with its own DEFAULT stays
    assert_eq!(
        err_detail(&mut s, "DROP FUNCTION m()"),
        (
            refused("m()"),
            "type ec depends on function m()\n\
             column b of table u depends on type ec"
                .into()
        )
    );
    assert_eq!(
        notices(&mut s, "DROP FUNCTION m() CASCADE"),
        cascade(&["type ec", "column b of table u"])
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(typname, ' ' ORDER BY typname) FROM pg_type \
             WHERE typname IN ('d4', 'kd', 'ep', 'ec')"
        ),
        "ep"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_proc WHERE proname = 'usek'"
        ),
        "0"
    );
    let _ = child.kill();
}

#[test]
fn a_public_function_a_builtin_hides_is_named_with_its_schema() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION public.lower(text) RETURNS text LANGUAGE sql IMMUTABLE AS 'SELECT ''x'''",
        "CREATE DOMAIN public.d3 AS text DEFAULT public.lower('A')",
        "CREATE TABLE t3 (id int, a text DEFAULT public.lower('B'), b d3)",
        "INSERT INTO t3 (id) VALUES (1)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT * FROM t3"), "1|x|x");
    let detail = |f: &str| {
        format!(
            "type d3 depends on function {f}\n\
             column b of table t3 depends on type d3\n\
             default value for column a of table t3 depends on function {f}"
        )
    };
    let f = "public.lower(text)";
    assert_eq!(
        err_detail(&mut s, "DROP FUNCTION public.lower(text)"),
        (refused(f), detail(f))
    );
    // public ahead of pg_catalog reaches the user's by its bare name
    ok(&mut s, "SET search_path = public, pg_catalog");
    let f = "lower(text)";
    assert_eq!(
        err_detail(&mut s, "DROP FUNCTION public.lower(text)"),
        (refused(f), detail(f))
    );
    ok(&mut s, "RESET search_path");
    assert_eq!(
        notices(&mut s, "DROP FUNCTION public.lower(text) CASCADE"),
        cascade(&[
            "type d3",
            "column b of table t3",
            "default value for column a of table t3"
        ])
    );
    ok(&mut s, "INSERT INTO t3 (id) VALUES (2)");
    assert_eq!(one(&mut s, "SELECT * FROM t3 ORDER BY id"), "1|x,2|NULL");
    let _ = child.kill();
}
