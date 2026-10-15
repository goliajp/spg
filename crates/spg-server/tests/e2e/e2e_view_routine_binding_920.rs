//! 9.2.0 — a view binds the user functions it calls and the user types it
//! casts to when it is made.
//!
//! SPG kept the names as written and resolved them under the reader's
//! search path: with the path empty the view's function did not exist, a
//! view made under `s, public` called another schema's function of the
//! same name once one existed, a rename or move broke it, DROP FUNCTION
//! did not see it, and `pg_get_viewdef` printed a qualified call as the
//! schema's name alone. Expected values are PostgreSQL 18.6's for the same
//! statements; each state is read again after the server is killed, and
//! after a checkpoint and another kill.

use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_view_calls_the_functions_and_types_it_was_made_with() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION f10(int, int) RETURNS int LANGUAGE sql AS $$ SELECT $1 * 10 + $2 $$",
        "CREATE TYPE mood AS ENUM ('ok')",
        "CREATE TABLE tt (a int)",
        "INSERT INTO tt VALUES (1)",
        "CREATE VIEW v AS SELECT f10(1, 2) AS x, 'ok'::mood AS m, f10(a, a) AS y FROM tt",
        "CREATE SCHEMA s",
        "CREATE FUNCTION s.g(int) RETURNS int LANGUAGE sql AS $$ SELECT $1 + 100 $$",
        "CREATE TYPE s.st AS ENUM ('x')",
        "SET search_path = s, public",
        "CREATE VIEW public.v2 AS SELECT g(a) AS z, 'x'::st AS e FROM tt WHERE g(a) > 0",
        "CREATE MATERIALIZED VIEW public.mv AS SELECT g(a) AS z FROM tt",
        "RESET search_path",
        // a function of the same name the default path reaches first
        "CREATE FUNCTION g(int) RETURNS int LANGUAGE sql AS $$ SELECT $1 + 1 $$",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, "SELECT * FROM v"), "12|ok|11");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('v'::regclass)"),
            " SELECT f10(1, 2) AS x,\n    'ok'::mood AS m,\n    f10(a, a) AS y\n   FROM tt;"
        );
        assert_eq!(one(s, "SELECT * FROM v2"), "101|x");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('v2'::regclass)"),
            " SELECT s.g(a) AS z,\n    'x'::s.st AS e\n   FROM tt\n  WHERE (s.g(a) > 0);"
        );
        ok(s, "SET search_path = ''");
        assert_eq!(one(s, "SELECT * FROM public.v"), "12|ok|11");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('public.v'::regclass)"),
            " SELECT public.f10(1, 2) AS x,\n    'ok'::public.mood AS m,\n    \
             public.f10(a, a) AS y\n   FROM public.tt;"
        );
        ok(s, "SET search_path = s");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('public.v2'::regclass)"),
            " SELECT g(a) AS z,\n    'x'::st AS e\n   FROM public.tt\n  WHERE (g(a) > 0);"
        );
        ok(s, "RESET search_path");
        let (msg, detail) = err_detail(s, "DROP FUNCTION f10(int, int)");
        assert_eq!(
            msg,
            "2BP01 cannot drop function f10(integer,integer) because other objects depend on it"
        );
        assert_eq!(detail, "view v depends on function f10(integer,integer)");
    });
    let mut s = reconnect(&dir);
    for sql in [
        "ALTER FUNCTION s.g(int) RENAME TO g2",
        "CREATE SCHEMA s2",
        "ALTER FUNCTION s.g2(int) SET SCHEMA s2",
        "REFRESH MATERIALIZED VIEW mv",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT * FROM v2"), "101|x");
    assert_eq!(
        one(&mut s, "SELECT pg_get_viewdef('v2'::regclass)"),
        " SELECT s2.g2(a) AS z,\n    'x'::s.st AS e\n   FROM tt\n  WHERE (s2.g2(a) > 0);"
    );
    assert_eq!(one(&mut s, "SELECT * FROM mv"), "101");
    assert_eq!(
        one(&mut s, "SELECT pg_get_viewdef('mv'::regclass)"),
        " SELECT s2.g2(a) AS z\n   FROM tt;"
    );
    let (msg, detail) = err_detail(&mut s, "DROP FUNCTION s2.g2(int)");
    assert_eq!(
        msg,
        "2BP01 cannot drop function s2.g2(integer) because other objects depend on it"
    );
    assert_eq!(
        detail,
        "view v2 depends on function s2.g2(integer)\n\
         materialized view mv depends on function s2.g2(integer)"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A user function named like a built-in one is not what a bare call of
/// the built-in's own signature reaches, so the view keeps calling the
/// built-in under every path.
#[test]
fn a_call_a_built_in_answers_stays_with_the_built_in() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE FUNCTION lower(text) RETURNS text LANGUAGE sql AS $$ SELECT 'user' $$",
    );
    ok(&mut s, "CREATE VIEW v AS SELECT lower('A'::text) AS l");
    for path in ["DEFAULT", "''"] {
        ok(&mut s, &format!("SET search_path = {path}"));
        assert_eq!(one(&mut s, "SELECT * FROM public.v"), "a");
        assert_eq!(
            one(&mut s, "SELECT pg_get_viewdef('public.v'::regclass)"),
            " SELECT lower('A'::text) AS l;"
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A view casting to a user type, or to its array, follows the type's
/// rename and move, and DROP TYPE lists it among the type's other uses in
/// the order they were made.
#[test]
fn a_view_follows_the_types_it_casts_to() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TYPE s.st AS ENUM ('x', 'y')",
        "CREATE VIEW v AS SELECT 'x'::s.st AS e",
        "CREATE TABLE tc (c s.st)",
        "CREATE MATERIALIZED VIEW mv AS SELECT 'y'::s.st AS e",
        "SET search_path = s, public",
        "CREATE VIEW public.v2 AS SELECT 'y'::st AS e, '{x}'::st[] AS a",
        "RESET search_path",
        "CREATE TYPE mood AS ENUM ('ok')",
        "CREATE VIEW v3 AS SELECT '{ok}'::mood[] AS a, 'ok'::mood AS m",
        "ALTER TYPE s.st RENAME TO st2",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, "SELECT * FROM v, v2"), "x|y|{x}");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('v2'::regclass)"),
            " SELECT 'y'::s.st2 AS e,\n    '{x}'::s.st2[] AS a;"
        );
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('v3'::regclass)"),
            " SELECT '{ok}'::mood[] AS a,\n    'ok'::mood AS m;"
        );
    });
    let mut s = reconnect(&dir);
    ok(&mut s, "CREATE SCHEMA s3");
    ok(&mut s, "ALTER TYPE s.st2 SET SCHEMA s3");
    assert_eq!(one(&mut s, "SELECT * FROM v, v2, mv"), "x|y|{x}|y");
    assert_eq!(
        one(&mut s, "SELECT pg_get_viewdef('v2'::regclass)"),
        " SELECT 'y'::s3.st2 AS e,\n    '{x}'::s3.st2[] AS a;"
    );
    let (msg, detail) = err_detail(&mut s, "DROP TYPE s3.st2");
    assert_eq!(
        msg,
        "2BP01 cannot drop type s3.st2 because other objects depend on it"
    );
    assert_eq!(
        detail,
        "view v depends on type s3.st2\n\
         column c of table tc depends on type s3.st2\n\
         materialized view mv depends on type s3.st2\n\
         view v2 depends on type s3.st2"
    );
    ok(&mut s, "DROP TYPE s3.st2 CASCADE");
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_class WHERE relname IN ('v', 'v2', 'mv')"
        ),
        "0"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A view's user operator is bound too: written `OPERATOR(s.op)` off the
/// path, following `SET SCHEMA`, and holding off `DROP OPERATOR`.
#[test]
fn a_view_keeps_the_operator_it_was_made_with() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE tt (a int)",
        "INSERT INTO tt VALUES (1)",
        "CREATE FUNCTION s.op(int, int) RETURNS int LANGUAGE sql AS $$ SELECT $1 - $2 $$",
        "CREATE OPERATOR s.### (LEFTARG = int, RIGHTARG = int, FUNCTION = s.op)",
        "SET search_path = s, public",
        "CREATE VIEW public.v3 AS SELECT a ### 5 AS o FROM tt",
        "RESET search_path",
        "CREATE FUNCTION pop(int, int) RETURNS int LANGUAGE sql AS $$ SELECT $1 * $2 $$",
        "CREATE OPERATOR %% (LEFTARG = int, RIGHTARG = int, FUNCTION = pop)",
        "CREATE MATERIALIZED VIEW mv4 AS SELECT a %% 3 AS p FROM tt",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, "SELECT * FROM v3"), "-4");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('v3'::regclass)"),
            " SELECT (a OPERATOR(s.###) 5) AS o\n   FROM tt;"
        );
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('mv4'::regclass)"),
            " SELECT (a %% 3) AS p\n   FROM tt;"
        );
        ok(s, "SET search_path = ''");
        assert_eq!(one(s, "SELECT * FROM public.mv4"), "3");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('public.mv4'::regclass)"),
            " SELECT (a OPERATOR(public.%%) 3) AS p\n   FROM public.tt;"
        );
        ok(s, "RESET search_path");
        let (msg, detail) = err_detail(s, "DROP OPERATOR %% (int, int)");
        assert_eq!(
            msg,
            "2BP01 cannot drop operator %%(integer,integer) because other objects depend on it"
        );
        assert_eq!(
            detail,
            "materialized view mv4 depends on operator %%(integer,integer)"
        );
    });
    let mut s = reconnect(&dir);
    ok(&mut s, "CREATE SCHEMA s2");
    ok(&mut s, "ALTER OPERATOR s.### (int, int) SET SCHEMA s2");
    assert_eq!(one(&mut s, "SELECT * FROM v3"), "-4");
    assert_eq!(
        one(&mut s, "SELECT pg_get_viewdef('v3'::regclass)"),
        " SELECT (a OPERATOR(s2.###) 5) AS o\n   FROM tt;"
    );
    let (_, detail) = err_detail(&mut s, "DROP OPERATOR s2.### (int, int)");
    assert_eq!(
        detail,
        "view v3 depends on operator s2.###(integer,integer)"
    );
    ok(&mut s, "DROP OPERATOR s2.### (int, int) CASCADE");
    assert_eq!(
        one(&mut s, "SELECT count(*) FROM pg_class WHERE relname = 'v3'"),
        "0"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// Where a symbol names several operators only the operand types tell
/// which a view uses: dropping another one is not held off, and an
/// operator of another schema is not what the view was bound to.
#[test]
fn an_overloaded_operator_is_not_bound_by_its_symbol_alone() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION pi2(int, int) RETURNS int LANGUAGE sql AS $$ SELECT $1 * $2 $$",
        "CREATE FUNCTION pt2(text, text) RETURNS text LANGUAGE sql AS $$ SELECT $1 || $2 $$",
        "CREATE OPERATOR %% (LEFTARG = int, RIGHTARG = int, FUNCTION = pi2)",
        "CREATE OPERATOR %% (LEFTARG = text, RIGHTARG = text, FUNCTION = pt2)",
        "CREATE VIEW vi AS SELECT 2 %% 3 AS p",
        "DROP OPERATOR %% (text, text)",
        "CREATE SCHEMA s",
        "CREATE FUNCTION s.si(int, int) RETURNS int LANGUAGE sql AS $$ SELECT $1 - $2 $$",
        "CREATE OPERATOR s.### (LEFTARG = int, RIGHTARG = int, FUNCTION = s.si)",
        "CREATE FUNCTION pt3(text, text) RETURNS text LANGUAGE sql AS $$ SELECT $2 || $1 $$",
        "CREATE OPERATOR ### (LEFTARG = text, RIGHTARG = text, FUNCTION = pt3)",
        "SET search_path = s, public",
        "CREATE VIEW public.vt AS SELECT 'a'::text ### 'b'::text AS t",
        "RESET search_path",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT * FROM vi"), "6");
    assert_eq!(one(&mut s, "SELECT * FROM vt"), "ba");
    child.kill().unwrap();
    child.wait().unwrap();
}
