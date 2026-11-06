//! 9.2.0 — VACUUM and ANALYZE take a list of relations, each with its own
//! column list, as PostgreSQL 18.6 does: `ANALYZE a, b` was a syntax
//! error and `VACUUM a, b` left `b` alone. Every name is resolved before
//! any work, so a missing one leaves nothing done; then each column list
//! is checked when its table is analysed; a system relation or a table the
//! role may not maintain draws its warning in the list's order. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

fn stamped(s: &mut std::net::TcpStream, column: &str) -> Vec<String> {
    ok(
        s,
        &format!(
            "select relname || ' ' || ({column} is not null) from pg_stat_user_tables \
             where relname in ('va', 'vb', 'vc', 'vd') order by relname"
        ),
    )
}

#[test]
fn vacuum_and_analyze_take_a_list() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let s = &mut s;
    for sql in [
        "create table va (x int, y int)",
        "create table vb (z int)",
        "create table vc (q int)",
        "create table vd (q int)",
        "insert into va select g, g from generate_series(1, 100) g",
        "insert into vb select g from generate_series(1, 50) g",
    ] {
        ok(s, sql);
    }
    // a missing name is the error before anything is done
    assert_eq!(
        err_detail(s, "analyze vd, nosuch").0,
        "42P01 relation \"nosuch\" does not exist"
    );
    assert_eq!(
        err_detail(s, "vacuum vd, nosuch").0,
        "42P01 relation \"nosuch\" does not exist"
    );
    ok(s, "analyze va, vb");
    assert_eq!(
        ok(
            s,
            "select relname || ' ' || reltuples from pg_class where relname in ('va', 'vb') \
             order by 1"
        ),
        ["va 100", "vb 50"]
    );
    assert_eq!(
        stamped(s, "last_analyze"),
        ["va true", "vb true", "vc false", "vd false"]
    );
    ok(s, "vacuum va, vb");
    assert_eq!(
        stamped(s, "last_vacuum"),
        ["va true", "vb true", "vc false", "vd false"]
    );
    for sql in [
        "vacuum (analyze) va (x), vb",
        "vacuum analyze va (x), vb",
        "analyze va (x, y), vb (z)",
        "analyze va (x), va (y)",
        "analyse va",
        "analyze verbose va",
        "analyze (verbose) va, vb",
        "analyze (skip_locked) va",
        "analyze (buffer_usage_limit '1MB') va",
    ] {
        ok(s, sql);
    }
    // a column list is checked when its table is analysed, after every
    // name is resolved
    assert_eq!(
        err_detail(s, "analyze vc, va (nope)").0,
        "42703 column \"nope\" of relation \"va\" does not exist"
    );
    assert_eq!(
        err_detail(s, "analyze va (nope), nosuch").0,
        "42P01 relation \"nosuch\" does not exist"
    );
    assert_eq!(
        err_detail(s, "analyze va (x, x)").0,
        "42701 column \"x\" of relation \"va\" appears more than once"
    );
    for sql in ["vacuum va (x)", "vacuum va, vb (z)"] {
        assert_eq!(
            err_detail(s, sql).0,
            "0A000 ANALYZE option must be specified when a column list is provided",
            "{sql}"
        );
    }
    assert_eq!(
        err_detail(s, "analyze (freeze) va").0,
        "42601 unrecognized ANALYZE option \"freeze\""
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_skipped_relation_warns_in_the_lists_order() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let s = &mut s;
    for sql in [
        "create table va (x int)",
        "create table vb (z int)",
        "create role vr",
    ] {
        ok(s, sql);
    }
    ok(s, "analyze pg_class, va");
    ok(s, "set role vr");
    let warned = |s: &mut std::net::TcpStream, sql| -> Vec<String> {
        notices(s, sql).into_iter().map(|(m, _)| m).collect()
    };
    assert_eq!(
        warned(s, "analyze va, vb"),
        [
            "permission denied to analyze \"va\", skipping it",
            "permission denied to analyze \"vb\", skipping it",
        ]
    );
    assert_eq!(
        warned(s, "analyze pg_class, va"),
        [
            "permission denied to analyze \"pg_class\", skipping it",
            "permission denied to analyze \"va\", skipping it",
        ]
    );
    assert_eq!(
        warned(s, "vacuum vb, pg_class"),
        [
            "permission denied to vacuum \"vb\", skipping it",
            "permission denied to vacuum \"pg_class\", skipping it",
        ]
    );
    ok(s, "reset role");
    child.kill().unwrap();
    child.wait().unwrap();
}
