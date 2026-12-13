//! 9.2.0 — the built-in functions are objects a statement can name.
//!
//! `DROP FUNCTION lower(text)` said the function does not exist (and with
//! IF EXISTS dropped nothing and succeeded), and `COMMENT ON FUNCTION`
//! could not name one. The functions SPG adds beyond PostgreSQL's list
//! were numbered above 16384, where a fresh PostgreSQL database has no
//! `pg_proc` row. Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_error_position_900::{open, refused, run};
use crate::e2e_table_locks_920::ok;

#[test]
fn builtin_functions_are_pinned_and_commentable() {
    let dir = common::tmp_base().join(format!("spg-e2e-builtin-fn-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    assert_eq!(
        ok(&mut s, "SELECT count(*) FROM pg_proc WHERE oid >= 16384"),
        ["0"]
    );
    let pinned =
        |f: &str| format!("cannot drop function {f} because it is required by the database system");
    for (sql, code, msg) in [
        ("DROP FUNCTION lower(text)", "2BP01", pinned("lower(text)")),
        (
            "DROP FUNCTION IF EXISTS lower(text)",
            "2BP01",
            pinned("lower(text)"),
        ),
        (
            "DROP FUNCTION pg_catalog.upper(text)",
            "2BP01",
            pinned("upper(text)"),
        ),
        ("DROP FUNCTION pi", "2BP01", pinned("pi()")),
        ("DROP FUNCTION abs(int4)", "2BP01", pinned("abs(integer)")),
        ("DROP ROUTINE row_number()", "2BP01", pinned("row_number()")),
        (
            "DROP FUNCTION lower(integer)",
            "42883",
            "function lower(integer) does not exist".into(),
        ),
        // every name is found before a built-in is refused
        (
            "DROP FUNCTION lower(text), nosuch(int)",
            "42883",
            "function nosuch(integer) does not exist".into(),
        ),
        (
            "DROP PROCEDURE lower(text)",
            "42809",
            "lower(text) is not a procedure".into(),
        ),
        (
            "DROP PROCEDURE pi",
            "42883",
            "could not find a procedure named \"pi\"".into(),
        ),
        (
            "DROP FUNCTION lower",
            "42725",
            "function name \"lower\" is not unique".into(),
        ),
    ] {
        let (got_code, got_msg, _) = refused(&mut s, sql);
        assert_eq!(
            (got_code.as_str(), got_msg.lines().next().unwrap()),
            (code, msg.as_str()),
            "{sql}"
        );
    }
    run(&mut s, "COMMENT ON FUNCTION lower(text) IS 'x'");
    assert_eq!(
        ok(
            &mut s,
            "SELECT obj_description('lower(text)'::regprocedure, 'pg_proc')"
        ),
        ["x"]
    );
    run(&mut s, "CREATE ROLE plainb");
    run(&mut s, "SET ROLE plainb");
    for (sql, msg) in [
        (
            "DROP FUNCTION lower(text)",
            "must be owner of function lower",
        ),
        (
            "COMMENT ON FUNCTION lower(text) IS 'y'",
            "must be owner of function lower",
        ),
    ] {
        let (got_code, got_msg, _) = refused(&mut s, sql);
        assert_eq!(
            (got_code.as_str(), got_msg.as_str()),
            ("42501", msg),
            "{sql}"
        );
    }
    run(&mut s, "RESET ROLE");
    assert_eq!(ok(&mut s, "SELECT lower('A')"), ["a"]);
}

#[test]
fn drop_builtin_aggregate_message_uses_the_catalog_signature() {
    let (child, mut s) =
        crate::e2e_drop_column_920::start(&crate::e2e_table_locks_920::unique_dir());
    let _child = common::ChildGuard(child);
    for (sql, signature) in [
        (
            "DROP AGGREGATE regr_sxy(float8, float8)",
            "regr_sxy(double precision,double precision)",
        ),
        ("DROP AGGREGATE pg_catalog.count(*)", "count()"),
    ] {
        let (code, message, _) = refused(&mut s, sql);
        assert_eq!(code, "2BP01");
        assert_eq!(
            message,
            format!(
                "cannot drop function {signature} because it is required by the database system"
            )
        );
    }
    let (code, message, _) = refused(&mut s, "DROP AGGREGATE sum(integer), missing(int,text)");
    assert_eq!(code, "42883");
    assert_eq!(message, "aggregate missing(integer, text) does not exist");
}
