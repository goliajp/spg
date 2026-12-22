//! A routine named as a built-in whose body calls that name: PostgreSQL
//! 18.6 has the routine in the catalog when it reads a string body, and not
//! yet when it reads a `RETURN` or `BEGIN ATOMIC` body. Every answer is its.

use crate::e2e_copy_903::rows;
use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_error_position_900::{at, refused};
use crate::e2e_table_locks_920::{ok, unique_dir};

const FUNCTION: &str = "CREATE FUNCTION lpad(n int, w int) RETURNS text LANGUAGE sql";
const PROCEDURE: &str = "CREATE PROCEDURE lpad(n int, w int) LANGUAGE sql";
const GONE: &str = "function lpad(integer, integer) does not exist";

fn refuses(s: &mut std::net::TcpStream, sql: &str, code: &str, message: &str) {
    let (c, m, _) = refused(s, sql);
    assert_eq!((c.as_str(), m.as_str()), (code, message), "{sql}");
}

#[test]
fn a_string_body_calls_the_overload_it_makes() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(
        &mut s,
        &format!(
            "{FUNCTION} AS $$ SELECT coalesce(lpad(n::text, nullif(w, greatest(w, 21))), \
             lpad(n, 20)) $$"
        ),
    );
    drop(s);
    let child = across_restarts(&dir, child, |s| {
        let twenty = format!("{:>20}\n", 5);
        assert_eq!(rows(s, "SELECT lpad(5, 30)"), twenty);
        assert_eq!(rows(s, "SELECT lpad(5, 20)"), twenty);
        assert_eq!(rows(s, "SELECT lpad(5, 3)"), "  5\n");
    });
    drop(crate::common::ChildGuard(child));
}

#[test]
fn a_string_body_calls_it_from_any_part_of_a_statement() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE t (a text)");
    for body in [
        "SELECT lpad(n, 20) WHERE w > 20 UNION ALL SELECT lpad(n::text, w) WHERE w <= 20",
        "SELECT lpad(a::int, 20) FROM t",
        "SELECT x FROM (SELECT lpad(n, 20) AS x) q WHERE EXISTS (SELECT lpad(w, 1))",
        "WITH q AS (SELECT lpad(n, 20) AS x) SELECT x FROM q",
        "INSERT INTO t VALUES (lpad(n, 20)) RETURNING a",
        "INSERT INTO t SELECT lpad(n, 20) RETURNING a",
        "UPDATE t SET a = lpad(n, 20) RETURNING a",
        "DELETE FROM t WHERE a = lpad(n, 20) RETURNING a",
    ] {
        ok(&mut s, &format!("{FUNCTION} AS $$ {body} $$"));
        ok(&mut s, "DROP FUNCTION lpad(int, int)");
    }
}

#[test]
fn a_string_body_is_refused_for_another_built_in() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let gone = "function upper(integer) does not exist";
    for (made, body) in [
        (FUNCTION, "SELECT lpad(n, 20) || upper(7)"),
        (FUNCTION, "SELECT upper(7)"),
        (PROCEDURE, "SELECT upper(7) || lpad(n, 20)"),
        (PROCEDURE, "SELECT upper(7)"),
    ] {
        refuses(&mut s, &format!("{made} AS $$ {body} $$"), "42883", gone);
    }
    let other =
        "CREATE FUNCTION other(n int) RETURNS text LANGUAGE sql AS $$ SELECT lpad(n, 20) $$";
    refuses(&mut s, other, "42883", GONE);
}

#[test]
fn a_function_the_bodys_path_does_not_reach_is_not_called() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE SCHEMA off_path");
    let made = |name: &str, set: &str| {
        format!(
            "CREATE FUNCTION {name}(n int, w int) RETURNS text LANGUAGE sql {set} \
             AS $$ SELECT lpad(n, 20) $$"
        )
    };
    for sql in [
        made("off_path.lpad", ""),
        made("lpad", "SET search_path = off_path"),
    ] {
        refuses(&mut s, &sql, "42883", GONE);
    }
    ok(&mut s, &made("off_path.lpad", "SET search_path = off_path"));
    ok(&mut s, &made("public.lpad", ""));
}

#[test]
fn a_procedures_string_body_does_not_call_the_procedure() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let own = "lpad(integer, integer) is a procedure";
    for (args, code, message) in [
        ("n int, w int", "42809", own),
        ("n numeric, w bigint", "42809", own),
        ("n int, w int, f text DEFAULT 'x'", "42809", own),
        ("VARIADIC n int[]", "42809", own),
        ("n int", "42883", GONE),
        ("n bool, w int", "42883", GONE),
    ] {
        let sql = format!("CREATE PROCEDURE lpad({args}) LANGUAGE sql AS $$ SELECT lpad(7, 20) $$");
        refuses(&mut s, &sql, code, message);
    }
    ok(
        &mut s,
        &format!("{PROCEDURE} AS $$ SELECT lpad('x', 20) $$"),
    );
}

#[test]
fn a_standard_body_is_refused_at_the_call_not_the_declared_name() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (sql, call, position) in [
        (
            format!("{FUNCTION} RETURN lpad(n, 20)"),
            "lpad(n, 20)",
            "69",
        ),
        (
            format!("{FUNCTION} BEGIN ATOMIC SELECT lpad(n, 20); END"),
            "lpad(n, 20)",
            "82",
        ),
        (
            format!("{FUNCTION} RETURN lpad(5, 20)"),
            "lpad(5, 20)",
            "69",
        ),
        (
            format!("{FUNCTION} RETURN lpad('x', 2) || lpad(n, 20)"),
            "lpad(n, 20)",
            "85",
        ),
        (
            format!("{PROCEDURE} BEGIN ATOMIC SELECT lpad(n, 20); END"),
            "lpad(n, 20)",
            "70",
        ),
        (
            "CREATE OR REPLACE FUNCTION public.\"lpad\"(n int, w int) RETURNS text \
             LANGUAGE sql RETURN lpad(n, 20)"
                .into(),
            "lpad(n, 20)",
            "89",
        ),
    ] {
        let (code, message, got) = refused(&mut s, &sql);
        assert_eq!((code.as_str(), message.as_str()), ("42883", GONE), "{sql}");
        assert_eq!(at(&sql, call), position, "{sql}");
        assert_eq!(got.as_deref(), Some(position), "{sql}");
    }
}

// (statement, SQLSTATE, message)
const CHOSEN: &[(&str, &str, &str)] = &[
    (
        "CREATE PROCEDURE lpad(n int, f text) LANGUAGE sql AS $$ SELECT lpad(5, 'x') $$",
        "42809",
        "lpad(integer, unknown) is a procedure",
    ),
    (
        "CREATE PROCEDURE lpad(n int, w int, VARIADIC v int[] DEFAULT '{}') LANGUAGE sql AS $$ SELECT lpad(7, 20) $$",
        "42809",
        "lpad(integer, integer) is a procedure",
    ),
    (
        "CREATE PROCEDURE lpad(n int, w int, f text DEFAULT 'x', VARIADIC v int[] DEFAULT '{}') LANGUAGE sql AS $$ SELECT lpad(7, 20) $$",
        "42809",
        "lpad(integer, integer) is a procedure",
    ),
    (
        "CREATE PROCEDURE lpad(n int, w int, f text DEFAULT 'x', VARIADIC v int[] DEFAULT '{}') LANGUAGE sql AS $$ SELECT lpad(7, 20, 'z') $$",
        "42809",
        "lpad(integer, integer, unknown) is a procedure",
    ),
    (
        "CREATE PROCEDURE lpad(n int, f text) LANGUAGE sql AS $$ SELECT lpad(5, NULL) $$",
        "42809",
        "lpad(integer, unknown) is a procedure",
    ),
    (
        "CREATE PROCEDURE p(m mood) LANGUAGE sql AS $$ SELECT p('a'::mood) $$",
        "42809",
        "p(mood) is a procedure",
    ),
    (
        "CREATE PROCEDURE lpad(n int, f int) LANGUAGE sql AS $$ SELECT lpad(5, 'x') $$",
        "42809",
        "lpad(integer, unknown) is a procedure",
    ),
    (
        "CREATE PROCEDURE lpad(n int, w int, VARIADIC v int[]) LANGUAGE sql AS $$ SELECT lpad(7, 20) $$",
        "42883",
        "function lpad(integer, integer) does not exist",
    ),
    (
        "CREATE PROCEDURE lpad(n int, w int, VARIADIC v int[]) LANGUAGE sql AS $$ SELECT lpad(7, 20, 30) $$",
        "42809",
        "lpad(integer, integer, integer) is a procedure",
    ),
    (
        "CREATE PROCEDURE lpad(n int, w text, VARIADIC v int[] DEFAULT '{}') LANGUAGE sql AS $$ SELECT lpad(7, 20) $$",
        "42883",
        "function lpad(integer, integer) does not exist",
    ),
    (
        "CREATE PROCEDURE p(n int) LANGUAGE sql AS $$ SELECT p('a'::mood) $$",
        "42883",
        "function p(mood) does not exist",
    ),
    (
        "CREATE PROCEDURE p(n int) LANGUAGE sql AS $$ SELECT p(a) FROM t $$",
        "42809",
        "p(integer) is a procedure",
    ),
    (
        "CREATE PROCEDURE p(n int) LANGUAGE sql AS $$ SELECT p(5) $$",
        "42809",
        "p(integer) is a procedure",
    ),
    (
        "CREATE PROCEDURE lpad(n int, w int) LANGUAGE sql AS $$ SELECT lpad(a, b) FROM t $$",
        "42809",
        "lpad(integer, integer) is a procedure",
    ),
    (
        "CREATE PROCEDURE p(n int) LANGUAGE sql AS $$ SELECT (SELECT p(a) FROM t LIMIT 1) $$",
        "42809",
        "p(integer) is a procedure",
    ),
    (
        "CREATE PROCEDURE q9(n int) LANGUAGE sql AS $$ SELECT q9(5) $$",
        "42809",
        "q9(integer) is a procedure",
    ),
    (
        "CREATE PROCEDURE lpad(n int, w int) LANGUAGE sql AS $$ UPDATE t SET n = lpad(a, b) $$",
        "42809",
        "lpad(integer, integer) is a procedure",
    ),
    (
        "CREATE PROCEDURE lpad(n int, w int) LANGUAGE sql AS $$ DELETE FROM t WHERE lpad(a, b) IS NOT NULL $$",
        "42809",
        "lpad(integer, integer) is a procedure",
    ),
];

#[test]
fn a_procedure_is_chosen_by_the_calls_arguments() {
    let (_guard, mut s) = super::body_calls::made();
    for (sql, code, message) in CHOSEN {
        refuses(&mut s, sql, code, message);
    }
    assert_eq!(CHOSEN.len(), 18);
}
