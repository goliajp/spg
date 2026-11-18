//! Two checks that run once per row, and each matters only to some
//! statements: whether an assignment's text names an instant (a timestamp
//! or timestamptz column's question), and whether a call's built-in was
//! taken over by a superuser (a question while one is). Asked of every
//! row regardless, they doubled the instructions of a 40k-row
//! `INSERT ... SELECT` into an int and text table.

use spg_engine::Engine;
use spg_engine::cost_counters::{BUILTIN_TAKEOVER_SCANS, INSTANT_SOURCE_PARSES};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;

fn moved(counter: &AtomicU64, e: &mut Engine, sql: &str) -> u64 {
    let before = counter.load(Relaxed);
    e.execute(sql).unwrap();
    counter.load(Relaxed) - before
}

#[test]
fn only_a_timestamp_target_reads_its_text_as_an_instant() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    e.execute("CREATE TABLE z (id INT, at TIMESTAMPTZ)")
        .unwrap();
    e.execute("CREATE TABLE t (id INT PRIMARY KEY, pad TEXT)")
        .unwrap();
    let c = &INSTANT_SOURCE_PARSES;

    let zoned = moved(
        c,
        &mut e,
        "INSERT INTO z SELECT g, '2026-01-01 00:00+09' FROM generate_series(1, 50) g",
    );
    if !crate::counting("instant source", zoned >= 50) {
        return;
    }
    let zoned_named = moved(
        c,
        &mut e,
        "INSERT INTO z (at, id) SELECT '2026-01-01 00:00+09', g FROM generate_series(1, 50) g",
    );
    assert!(zoned_named >= 50, "a named timestamptz target still asks");
    let zoned_update = moved(c, &mut e, "UPDATE z SET at = '2026-01-02 00:00+09'");
    assert!(zoned_update >= 100, "an UPDATE of a timestamptz still asks");

    let plain = moved(
        c,
        &mut e,
        "INSERT INTO t SELECT g, repeat('y', 20) FROM generate_series(1, 500) g",
    );
    assert_eq!(plain, 0, "no text of an int and text row is parsed");
    let named = moved(
        c,
        &mut e,
        "INSERT INTO t (pad, id) SELECT repeat('y', 20), g FROM generate_series(501, 1000) g",
    );
    assert_eq!(named, 0, "nor on the named-column path");
    let update = moved(c, &mut e, "UPDATE t SET pad = 'x'");
    assert_eq!(update, 0, "nor by an UPDATE");
}

#[test]
fn calls_search_for_a_taken_over_builtin_only_while_one_is() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (pad TEXT)").unwrap();
    e.execute("INSERT INTO t SELECT 'p' || g FROM generate_series(1, 200) g")
        .unwrap();
    let c = &BUILTIN_TAKEOVER_SCANS;

    let before = moved(c, &mut e, "SELECT upper(pad) FROM t");
    e.execute("ALTER FUNCTION lower(text) RENAME TO lower2")
        .unwrap();
    let after = moved(c, &mut e, "SELECT upper(pad) FROM t");
    if !crate::counting("builtin takeover", after > 0) {
        return;
    }
    assert_eq!(before, 0, "nothing taken over, nothing searched");
}

#[test]
fn only_a_date_or_time_target_looks_for_a_relative_word() {
    let _one_at_a_time = crate::one_at_a_time();
    // a relative word reads the clock, which an embedded engine is given
    let mut e = Engine::new().with_clock(|| 1_700_000_000_000_000);
    e.execute("CREATE TABLE d (id INT, on_day DATE)").unwrap();
    e.execute("CREATE TABLE t (id INT, pad TEXT)").unwrap();
    let c = &spg_engine::cost_counters::RELATIVE_WORD_SCANS;

    let dated = moved(c, &mut e, "INSERT INTO d VALUES (1, 'today')");
    if !crate::counting("relative word", dated > 0) {
        return;
    }
    let plain = moved(
        c,
        &mut e,
        "INSERT INTO t SELECT g, repeat('y', 200) FROM generate_series(1, 500) g",
    );
    assert_eq!(plain, 0, "a text target never asks");
}

#[test]
fn a_query_vector_is_read_once_not_once_per_row() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    e.execute("CREATE TABLE kv (id INT, v vector(3))").unwrap();
    let c = &spg_engine::cost_counters::VECTOR_TEXT_PARSES;
    let stored = moved(
        c,
        &mut e,
        "INSERT INTO kv SELECT g, ('[' || g || ',1,2]')::vector FROM generate_series(1, 200) g",
    );
    if !crate::counting("vector text", stored >= 200) {
        return;
    }
    for sql in [
        "SELECT id FROM kv ORDER BY v <-> '[3,1,2]' LIMIT 3",
        "SELECT id FROM kv ORDER BY v <=> '[3,1,2]'::vector LIMIT 3",
        "SELECT count(*) FROM kv WHERE '[3,1,2]' <-> v < 10",
    ] {
        let read = moved(c, &mut e, sql);
        assert!(read <= 1, "{sql}: read the query vector {read} times");
    }
    // the extended protocol's prepared statement, bound once and run again
    let sql = "SELECT id FROM kv ORDER BY v <-> '[3,1,2]' LIMIT 3";
    let spg_sql::ast::Statement::Select(prepared) = spg_sql::parser::parse_statement(sql).unwrap()
    else {
        panic!("a SELECT");
    };
    let before = c.load(Relaxed);
    let none = spg_engine::CancelToken::none();
    e.execute_readonly_select_streaming_prepared(&prepared, none, |_| Ok(()))
        .unwrap();
    assert!(c.load(Relaxed) - before <= 1, "the prepared query too");
    let before = c.load(Relaxed);
    e.execute_readonly_select_streaming(
        "SELECT id FROM kv ORDER BY v <#> '[3,1,2]' LIMIT 3",
        spg_engine::CancelToken::none(),
        |_| Ok(()),
    )
    .unwrap();
    assert!(c.load(Relaxed) - before <= 1, "the streamed query too");
}
