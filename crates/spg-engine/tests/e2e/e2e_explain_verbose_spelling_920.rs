//! 9.2.0 — `EXPLAIN VERBOSE …` and `EXPLAIN ANALYZE VERBOSE …`, the
//! spellings without parentheses, and an option's `FALSE` / `0`
//! (`(COSTS FALSE)`), parse as in PostgreSQL 18.6; each was a syntax
//! error. `EXPLAIN VERBOSE ANALYZE` stays one, as there.

use spg_engine::{Engine, QueryResult};
use spg_sql::ast::Statement;

fn verbose(sql: &str) -> bool {
    match spg_sql::parser::parse_statement(sql).unwrap() {
        Statement::Explain(e) => e.verbose,
        other => panic!("{other:?}"),
    }
}

#[test]
fn verbose_and_false_options_parse() {
    let mut e = Engine::new();
    for sql in [
        "explain verbose select 1",
        "explain analyze verbose select 1",
        "explain (verbose) select 1",
        "explain (verbose false, costs off) select 1",
        "explain (verbose 0, costs off) select 1",
        "explain (costs false) select 1",
        "explain (analyze false, costs off) select 1",
    ] {
        let r = e.execute(sql);
        assert!(matches!(r, Ok(QueryResult::Rows { .. })), "{sql}: {r:?}");
    }
    assert!(verbose("explain verbose select 1"));
    assert!(verbose("explain analyze verbose select 1"));
    assert!(verbose("explain (verbose on) select 1"));
    assert!(!verbose("explain (verbose false) select 1"));
    assert!(!verbose("explain select 1"));
    assert!(e.execute("explain verbose analyze select 1").is_err());
}
