//! A routine's attributes and the parameters it runs with. `ALTER FUNCTION`
//! answered success for IMMUTABLE, STRICT, SECURITY DEFINER, LEAKPROOF,
//! PARALLEL and COST and changed nothing; `CREATE FUNCTION … SET` was a
//! syntax error, and `ALTER FUNCTION … SET` changed nothing either. A
//! setting now holds while the body runs, on every way a call is made,
//! and survives a restart. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, q, unique_dir};

const PROC: &str = "select provolatile, proisstrict, prosecdef, procost, proleakproof, \
                    proparallel from pg_proc where proname = 'f'";

fn rows(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    q(s, sql).unwrap()
}

#[test]
fn alter_function_changes_attributes() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create function f() returns int language sql as 'select 1'",
    );
    for sql in [
        "alter function f() immutable",
        "alter function f() strict",
        "alter function f() security definer",
        "alter function f() cost 7",
        "alter function f() leakproof",
        "alter function f() parallel safe",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(rows(&mut s, PROC), ["i|t|t|7|t|s"]);
    ok(
        &mut s,
        "alter function f() volatile called on null input security invoker \
         not leakproof parallel unsafe cost 100 restrict",
    );
    assert_eq!(rows(&mut s, PROC), ["v|f|f|100|f|u"]);
}

#[test]
fn a_routine_runs_with_its_settings() {
    let dir = unique_dir();
    {
        let (child, mut s) = start(&dir);
        let _guard = crate::common::ChildGuard(child);
        for sql in [
            "create schema s1",
            "create table s1.tt (x int)",
            "insert into s1.tt values (7)",
            "create function g1() returns text language sql \
             set search_path = s1, public set timezone to 'Asia/Tokyo' \
             as $$ select current_setting('search_path') || '/' || current_setting('timezone') $$",
            "create function g2() returns int language sql set search_path = s1 \
             as 'select x from tt'",
            "create function g3() returns int language plpgsql set search_path = s1 \
             as $$ declare r int; begin select x into r from tt; return r; end $$",
            // created after g2 and g3, whose bodies are checked on their own path
            "create table tt (x int)",
            "create function s1.inner2(int) returns int language sql immutable \
             as 'select $1 * 10'",
            "create function g4(int) returns int language sql immutable set search_path = s1 \
             as 'select inner2($1)'",
            "create table it (a int)",
            "insert into it values (1), (2)",
            "create index on it (g4(a))",
            "insert into it values (3)",
            "create function g5() returns text language sql set datestyle = 'SQL, DMY' \
             as $$ select '2020-01-02'::date::text $$",
            "create function g6() returns text language sql set timezone = 'Asia/Tokyo' \
             as $$ select '2020-01-01 00:00:00+00'::timestamptz::text $$",
            "create function g8() returns text language sql set work_mem = '9MB' \
             as $$ select current_setting('work_mem') from (values (1)) v(y) $$",
            "create function wp(v int) returns int language plpgsql set search_path = s1 \
             as $$ begin insert into tt values (v); return (select count(*) from tt); end $$",
            "create function wq(v int) returns int language sql set search_path = s1 \
             as $$ insert into tt values (v) returning x $$",
        ] {
            ok(&mut s, sql);
        }
        ok(&mut s, "set enable_seqscan = off");
        for (sql, want) in [
            (
                "select g1(), current_setting('search_path')",
                &["s1, public/Asia/Tokyo|\"$user\", public"][..],
            ),
            ("select g2()", &["7"]),
            ("select g3()", &["7"]),
            ("select a from it where g4(a) = 20", &["2"]),
            (
                "select g5(), '2020-01-02'::date::text",
                &["02/01/2020|2020-01-02"],
            ),
            ("select g6()", &["2020-01-01 09:00:00+09"]),
            ("select g8(), current_setting('work_mem')", &["9MB|4MB"]),
            ("select wp(5)", &["2"]),
            ("select wq(6)", &["6"]),
            (
                "select (select count(*) from s1.tt), (select count(*) from public.tt)",
                &["3|0"],
            ),
        ] {
            assert_eq!(rows(&mut s, sql), want, "{sql}");
        }
        // one change in the database image, one in the log after it
        ok(&mut s, "checkpoint");
        ok(&mut s, "alter function g2() set work_mem = '8MB' stable");
    }
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    assert_eq!(rows(&mut s, "select g2()"), ["7"]);
    assert_eq!(
        rows(&mut s, "select proconfig from pg_proc where proname = 'g1'"),
        ["{\"search_path=s1, public\",TimeZone=Asia/Tokyo}"]
    );
    assert_eq!(
        rows(
            &mut s,
            "select proconfig, provolatile from pg_proc where proname = 'g2'"
        ),
        ["{search_path=s1,work_mem=8MB}|s"]
    );
}

#[test]
fn settings_are_declared_altered_and_shown() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create function g1() returns text language sql \
         set search_path = s1, public set timezone to 'Asia/Tokyo' as $$ select 'x' $$",
    );
    assert_eq!(
        rows(&mut s, "select pg_get_functiondef('g1'::regproc)"),
        [
            "CREATE OR REPLACE FUNCTION public.g1()\n RETURNS text\n LANGUAGE sql\n \
          SET search_path TO 's1', 'public'\n SET \"TimeZone\" TO 'Asia/Tokyo'\n\
          AS $function$ select 'x' $function$\n"
        ]
    );
    let config = "select proconfig from pg_proc where proname = 'g1'";
    ok(&mut s, "alter function g1() set work_mem = '8MB'");
    ok(&mut s, "alter function g1() set search_path to default");
    assert_eq!(rows(&mut s, config), ["{TimeZone=Asia/Tokyo,work_mem=8MB}"]);
    ok(&mut s, "alter function g1() reset timezone");
    assert_eq!(rows(&mut s, config), ["{work_mem=8MB}"]);
    ok(&mut s, "alter function g1() reset all");
    assert_eq!(rows(&mut s, config), ["NULL"]);
    ok(&mut s, "alter function g1() set work_mem = '8MB'");
    ok(
        &mut s,
        "create or replace function g1() returns text language sql as $$ select 'x' $$",
    );
    assert_eq!(rows(&mut s, config), ["NULL"]);
    ok(
        &mut s,
        "create function g9() returns int language sql \
         set search_path = '\"$user\"', public, \"My S\" as $$ select 1 $$",
    );
    assert_eq!(
        rows(&mut s, "select proconfig from pg_proc where proname = 'g9'"),
        ["{\"search_path=\\\"\\\"\\\"$user\\\"\\\"\\\", public, \\\"My S\\\"\"}"]
    );
    let e = err(
        &mut s,
        "create function f7() returns int language sql set nosuch_param = 'x' as 'select 1'",
    );
    assert!(
        e.starts_with("42704 unrecognized configuration parameter"),
        "{e}"
    );
    let e = err(
        &mut s,
        "create function f8() returns int language sql set work_mem = 'abc' as 'select 1'",
    );
    assert!(
        e.starts_with("22023 invalid value for parameter \"work_mem\""),
        "{e}"
    );
}

#[test]
fn a_setting_only_a_superuser_may_make_is_checked_for_the_role() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create role nsu login",
        "grant usage, create on schema public to nsu",
        "create function g7() returns text language sql set log_statement = 'all' \
         as $$ select 'ran' $$",
        "grant execute on function g7() to nsu",
        "set role nsu",
    ] {
        ok(&mut s, sql);
    }
    let denied = "42501 permission denied to set parameter \"log_statement\"";
    for sql in [
        "create function g5() returns int language sql set log_statement = 'all' as 'select 1'",
        "select g7()",
    ] {
        assert!(err(&mut s, sql).starts_with(denied), "{sql}");
    }
    ok(&mut s, "reset role");
    assert_eq!(rows(&mut s, "select g7()"), ["ran"]);
}
