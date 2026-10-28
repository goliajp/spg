//! 9.2.0 — `regproc` and `regprocedure` input reads a function's name as
//! PostgreSQL 18.6 reads it: a quoted part as written (`"a""b"` is `a"b`),
//! an unquoted one folded, a written `public.` there and not along the
//! search path. SPG stripped the outer quotes only, so `'"a""b"."Fn"'`
//! named nothing, `'"PF"'` found `pf`, `'public.pf(int)'::regprocedure`
//! was not found once `public` was off the path, and a function it did
//! find came back unquoted (`a"b.Fn`).

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn regproc_input_reads_names_as_postgresql_reads_them() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "create schema \"a\"\"b\"",
        "create function \"a\"\"b\".\"Fn\"(\"in\" int, \"Big\" text) returns int \
         language sql as 'select $1'",
        "create function pf(x int) returns int language sql as 'select $1'",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("select '\"a\"\"b\".\"Fn\"'::regproc", "\"a\"\"b\".\"Fn\""),
        (
            "select ' \"a\"\"b\" . \"Fn\" '::regproc",
            "\"a\"\"b\".\"Fn\"",
        ),
        (
            "select '\"a\"\"b\".\"Fn\"(int, text)'::regprocedure",
            "\"a\"\"b\".\"Fn\"(integer,text)",
        ),
        (
            "select 'PF'::regproc || '|' || 'public.pf'::regproc || '|' || \
             'pf(integer)'::regprocedure || '|' || 'PF(int)'::regprocedure",
            "pf|pf|pf(integer)|pf(integer)",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), vec![want.to_string()], "{sql}");
    }
    for (sql, want) in [
        (
            "select '\"PF\"'::regproc",
            "42883 function \"\"PF\"\" does not exist",
        ),
        (
            "select '\"PF\"(int)'::regprocedure",
            "42883 function \"\"PF\"(int)\" does not exist",
        ),
        ("select 'a b'::regproc", "42602 invalid name syntax"),
        (
            "select 'x.y.z.w'::regproc",
            "42601 improper qualified name (too many dotted names): x.y.z.w",
        ),
    ] {
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
    }
    ok(&mut s, "set search_path = ''");
    assert_eq!(
        ok(
            &mut s,
            "select 'public.pf'::regproc || '|' || 'public.pf(int)'::regprocedure"
        ),
        vec!["public.pf|public.pf(integer)"]
    );
    assert_eq!(
        err_detail(&mut s, "select 'pf'::regproc").0,
        "42883 function \"pf\" does not exist"
    );
}
