//! `current_setting` where a statement's values are not computed by the
//! general evaluator: an INSERT's VALUES, and a PL/pgSQL body. Both
//! answered the parameter's default, whatever the session or the
//! function's SET clause had set. A function's own SET and `set_config`
//! were not run at all. Expected values are PostgreSQL 18.6's.

use crate::e2e_table_locks_920::{ok, q, unique_dir};

#[test]
fn values_and_plpgsql_read_the_sessions_settings() {
    let dir = unique_dir();
    let (child, mut s) = crate::e2e_drop_column_920::start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table w (v text)",
        "set work_mem = '6MB'",
        "insert into w values (current_setting('work_mem')), ('lit')",
        "insert into w values (upper(current_setting('work_mem')) || 'x')",
        "create function rd() returns text language plpgsql as \
         $$ declare x int := 1; begin x := x + 1; return current_setting('work_mem') || x; end $$",
        "create function wr() returns text language plpgsql set work_mem = '11MB' as \
         $$ begin insert into w values (current_setting('work_mem') || '?'); \
         return current_setting('work_mem'); end $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("select rd()", &["6MB2"][..]),
        ("select wr(), current_setting('work_mem')", &["11MB|6MB"]),
        (
            "select v from w order by v",
            &["11MB?", "6MB", "6MBx", "lit"],
        ),
    ] {
        assert_eq!(q(&mut s, sql).unwrap(), want, "{sql}");
    }
}

#[test]
fn a_function_changes_the_sessions_settings() {
    let dir = unique_dir();
    let (child, mut s) = crate::e2e_drop_column_920::start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let defs = [
        "create function f5() returns void language plpgsql as \
         $$ begin perform set_config('work_mem', '3MB', false); end $$",
        "create function f6() returns text language plpgsql as \
         $$ begin set work_mem = '2MB'; return current_setting('work_mem'); end $$",
        "create function sq() returns text language sql as \
         $$ select set_config('work_mem', '5MB', false) $$",
        "create function c1() returns text language plpgsql set work_mem = '9MB' as \
         $$ begin set local work_mem = '7MB'; return current_setting('work_mem'); end $$",
        "create function c2() returns text language plpgsql set work_mem = '9MB' as \
         $$ begin set work_mem = '8MB'; return current_setting('work_mem'); end $$",
        "create function c5() returns text language plpgsql set work_mem = '9MB' as \
         $$ begin perform set_config('work_mem', '6MB', true); \
         return current_setting('work_mem'); end $$",
        "create function c3() returns text language plpgsql as \
         $$ begin set local work_mem = '7MB'; return current_setting('work_mem'); end $$",
    ];
    for sql in defs {
        ok(&mut s, sql);
    }
    let now = "select current_setting('work_mem')";
    for (sql, want) in [
        ("select f5()", &[""][..]),
        (now, &["3MB"]),
        ("select f6(), current_setting('work_mem')", &["2MB|2MB"]),
        ("select sq(), current_setting('work_mem')", &["5MB|5MB"]),
        ("select c1(), current_setting('work_mem')", &["7MB|5MB"]),
        ("select c5(), current_setting('work_mem')", &["6MB|5MB"]),
        ("select c3()", &["7MB"]),
        (now, &["5MB"]),
        ("select c2()", &["8MB"]),
        (now, &["8MB"]),
    ] {
        assert_eq!(q(&mut s, sql).unwrap(), want, "{sql}");
    }
    ok(&mut s, "begin");
    ok(&mut s, "select sq()");
    ok(&mut s, "rollback");
    assert_eq!(q(&mut s, now).unwrap(), ["8MB"]);
}
