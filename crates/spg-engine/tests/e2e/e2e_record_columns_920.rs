//! 9.2.0 — a view's, a materialized view's or a CREATE TABLE AS column of
//! an anonymous row type is refused, as PostgreSQL 18.6 refuses it (42P16
//! `column "r" has pseudo-type record`); a table's own row type is a type,
//! and is taken. SPG made each relation. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn pseudo(c: &str) -> String {
    format!("ERROR:  42P16: column \"{c}\" has pseudo-type record")
}

#[test]
fn a_relation_has_no_column_of_an_anonymous_row_type() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE TABLE u (a int, b text)", String::new()),
        ("CREATE VIEW v1 AS SELECT row(1, 2) r", pseudo("r")),
        ("CREATE VIEW v2 AS SELECT row(a, b) FROM u", pseudo("row")),
        ("CREATE VIEW v3 AS SELECT (SELECT row(1, 2)) x", pseudo("x")),
        ("CREATE TABLE t1 AS SELECT row(1, 2) r", pseudo("r")),
        (
            "CREATE MATERIALIZED VIEW m1 AS SELECT row(1, 2) r",
            pseudo("r"),
        ),
        (
            "CREATE VIEW v5 AS SELECT 1 a, row(1, 2) b UNION SELECT 2, row(3, 4)",
            pseudo("b"),
        ),
        ("SELECT row(1, 2) r INTO t2", pseudo("r")),
        ("CREATE VIEW v4 AS SELECT u FROM u", String::new()),
        (
            "SELECT count(*) FROM pg_class WHERE relname IN ('v1', 't1', 'm1', 't2')",
            String::from("0"),
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

/// A NULL cast to `record` is a column of the pseudo-type too, whichever
/// statement makes the relation.
#[test]
fn a_null_record_column_is_refused_in_every_relation() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE VIEW v1 AS SELECT null::record r", pseudo("r")),
        (
            "CREATE MATERIALIZED VIEW m1 AS SELECT null::record r",
            pseudo("r"),
        ),
        ("CREATE TABLE t1 AS SELECT null::record r", pseudo("r")),
        ("SELECT null::record r INTO t2", pseudo("r")),
        ("CREATE VIEW v2 AS SELECT 1 a, null::record b", pseudo("b")),
        (
            "SELECT count(*) FROM pg_class WHERE relname IN ('v1', 'm1', 't1', 't2', 'v2')",
            String::from("0"),
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

/// A policy's row constructor is written back `ROW(...)`, as PostgreSQL
/// writes it (SPG wrote `row(...)`).
#[test]
fn a_policys_row_constructor_is_written_in_capitals() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE TABLE u (a int, b text)", ""),
        ("CREATE POLICY rp ON u USING (row(a, b) IS NOT NULL)", ""),
        (
            "SELECT pg_get_expr(polqual, polrelid) FROM pg_policy WHERE polname = 'rp'",
            "(ROW(a, b) IS NOT NULL)",
        ),
        (
            "SELECT qual FROM pg_policies WHERE policyname = 'rp'",
            "(ROW(a, b) IS NOT NULL)",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
