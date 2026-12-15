//! A literal pattern of MySQL's `regexp_like` / `REGEXP` in a filter is
//! compiled once for the statement. Sent to the call per row instead, it
//! compiled the pattern for every row it was asked about; so did any pattern
//! of `regexp_instr`, `regexp_substr` and `regexp_replace`, which now compile
//! each distinct pattern once.

use spg_engine::Engine;
use spg_engine::cost_counters::MYSQL_REGEX_COMPILES;
use std::sync::atomic::Ordering::Relaxed;

#[test]
fn mysql_regexp_compiled_once_per_statement() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e.execute("CREATE TABLE t (c VARCHAR(20), b VARCHAR(20) COLLATE utf8mb4_bin)")
        .unwrap();
    e.execute(
        "INSERT INTO t SELECT concat('row', g), concat('row', g) FROM generate_series(1, 400) g",
    )
    .unwrap();
    for sql in [
        "SELECT count(*) FROM t WHERE c REGEXP 'ROW1'",
        "SELECT count(*) FROM t WHERE b NOT RLIKE 'row1'",
        "SELECT count(*) FROM t WHERE regexp_like(c, '^row[0-9]+$', 'c')",
        "SELECT count(regexp_replace(c, '[a-zß]', 'x')) FROM t",
        "SELECT sum(length(regexp_substr(c, '[a-zß]+'))) FROM t",
        "SELECT sum(regexp_instr(c, '[一-龥]+')), sum(regexp_instr(b, 'ROW')) FROM t",
        "SELECT count(regexp_substr(c, left(b, 3))) FROM t",
    ] {
        let before = MYSQL_REGEX_COMPILES.load(Relaxed);
        e.execute(sql).unwrap();
        let moved = MYSQL_REGEX_COMPILES.load(Relaxed) - before;
        if !crate::counting("mysql regexp compiles", moved > 0) {
            return;
        }
        assert!(moved < 10, "{sql}: compiled {moved} times over 400 rows");
    }
}

/// A pattern column whose rows cycle through more distinct patterns than a
/// small cache holds still compiles each pattern once, not once per row.
#[test]
fn mysql_regexp_pattern_column_compiled_once_per_pattern() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e.execute("CREATE TABLE t (s VARCHAR(40), p VARCHAR(16))")
        .unwrap();
    e.execute(
        "INSERT INTO t SELECT concat('Row', g, ' Straße abc'), \
         elt(g % 12 + 1, 'row1', 'STRASSE', 'ABC', 'x+y', 'b.c', '^row', \
         'ẞ$', '[0-9]+5', 'straße', '[a-zß]', 'q1', 'zz') \
         FROM generate_series(1, 480) g",
    )
    .unwrap();
    let before = MYSQL_REGEX_COMPILES.load(Relaxed);
    e.execute("SELECT sum(regexp_instr(s, p)) FROM t").unwrap();
    let moved = MYSQL_REGEX_COMPILES.load(Relaxed) - before;
    if !crate::counting("mysql regexp compiles", moved > 0) {
        return;
    }
    assert!(
        moved <= 12,
        "compiled {moved} times for 12 patterns over 480 rows"
    );
    // forty patterns, more than are kept: most rows still find theirs
    e.execute("CREATE TABLE u (s VARCHAR(40), p VARCHAR(16))")
        .unwrap();
    e.execute(
        "INSERT INTO u SELECT concat('p', g), concat('p', g % 40) FROM generate_series(1, 400) g",
    )
    .unwrap();
    let before = MYSQL_REGEX_COMPILES.load(Relaxed);
    e.execute("SELECT sum(regexp_instr(s, p)) FROM u").unwrap();
    let moved = MYSQL_REGEX_COMPILES.load(Relaxed) - before;
    assert!(
        moved < 200,
        "compiled {moved} times for 40 patterns over 400 rows"
    );
}
