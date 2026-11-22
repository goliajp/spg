//! 9.2.0 — `ts_stat(query [, weights])`, which SPG refused as a missing
//! function: per lexeme of the tsvectors the query returns, the documents
//! holding it and its entries, as PostgreSQL 18.6 counts them (a lexeme
//! with no positions is one entry; with weights only positions of those
//! weights count; letters other than A to D are ignored), and 22023 for a
//! query that does not return one tsvector column. Expected values are
//! PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn ts_stat_counts_as_postgresql_counts() {
    let mut e = Engine::new();
    let refused = "ERROR:  22023: ts_stat query must return one tsvector column";
    for (sql, want) in [
        ("CREATE TABLE d (v tsvector)", ""),
        (
            "INSERT INTO d VALUES ('a:1,3 b:2'), ('a:5A c'), ('b c:4B'), (NULL)",
            "",
        ),
        (
            "SELECT * FROM ts_stat('select v from d') ORDER BY 1",
            "a|2|3\nb|2|2\nc|2|2",
        ),
        (
            "SELECT * FROM ts_stat('select v from d', 'ab') ORDER BY 1",
            "a|1|1\nc|1|1",
        ),
        (
            "SELECT * FROM ts_stat('select v from d', 'd') ORDER BY 1",
            "a|1|2\nb|1|1",
        ),
        (
            "SELECT * FROM ts_stat('select v from d', 'x') ORDER BY 1",
            "a|2|3\nb|2|2\nc|2|2",
        ),
        ("SELECT * FROM ts_stat('select 1')", refused),
        ("SELECT * FROM ts_stat('select v, v from d')", refused),
        (
            "SELECT pg_typeof(ndoc), pg_typeof(nentry) FROM ts_stat('select v from d') LIMIT 1",
            "integer|integer",
        ),
        (
            "SELECT count(*) FROM pg_proc WHERE proname = 'ts_stat'",
            "2",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
