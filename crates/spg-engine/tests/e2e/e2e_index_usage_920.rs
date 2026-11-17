//! `pg_stat_user_indexes` counts each index's own scans. Every row read 0,
//! so a monitoring query looking for unused indexes listed all of them as
//! safe to drop, the primary keys that every join used among them.

use spg_engine::{CancelToken, Engine, QueryResult};

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

fn rows(e: &mut Engine, sql: &str) -> Vec<Vec<String>> {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect()
            })
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

/// `name=scans/rows` for each index of the listed tables.
fn usage(e: &mut Engine, tables: &str) -> String {
    let sql = format!(
        "SELECT string_agg(indexrelname || '=' || idx_scan || '/' || idx_tup_read, ' ' \
         ORDER BY indexrelname) FROM pg_stat_user_indexes WHERE relname IN ({tables})"
    );
    rows(e, &sql).remove(0).remove(0)
}

/// With a clock, so `last_idx_scan` has a time to record.
fn fixture() -> Engine {
    let mut e = Engine::new().with_clock(|| 1_700_000_000_000_000);
    ok(
        &mut e,
        "CREATE TABLE t (id int PRIMARY KEY, a int, s text, b int)",
    );
    ok(
        &mut e,
        "INSERT INTO t SELECT g, g, 'v' || g, g % 10 FROM generate_series(1, 2000) g",
    );
    ok(&mut e, "CREATE INDEX t_a ON t (a)");
    ok(&mut e, "CREATE INDEX t_e ON t ((a + 1))");
    ok(&mut e, "CREATE INDEX t_l ON t (lower(s))");
    ok(&mut e, "CREATE INDEX t_ba ON t (b, a)");
    e
}

#[test]
fn each_index_counts_the_scans_that_used_it() {
    let mut e = fixture();
    assert_eq!(
        usage(&mut e, "'t'"),
        "t_a=0/0 t_ba=0/0 t_e=0/0 t_l=0/0 t_pkey=0/0"
    );
    for sql in [
        "SELECT count(*) FROM t WHERE id = 5",
        "SELECT count(*) FROM t WHERE a = 7",
        "SELECT count(*) FROM t WHERE a + 1 = 8",
        "SELECT count(*) FROM t WHERE lower(s) = 'v9'",
        "SELECT count(*) FROM t WHERE b = 3 AND a = 13",
        "UPDATE t SET s = 'x' WHERE id = 10",
        "DELETE FROM t WHERE id = 11",
    ] {
        ok(&mut e, sql);
    }
    // an IN list is one scan of the index, returning its three rows
    ok(&mut e, "SELECT count(*) FROM t WHERE id IN (1, 2, 3)");
    assert_eq!(
        usage(&mut e, "'t'"),
        "t_a=1/1 t_ba=1/1 t_e=1/1 t_l=1/1 t_pkey=4/6"
    );
    // the table's idx_scan is its indexes' added up, as PostgreSQL defines it
    assert_eq!(
        rows(
            &mut e,
            "SELECT idx_scan, idx_tup_fetch FROM pg_stat_user_tables WHERE relname = 't'"
        ),
        vec![vec!["8", "10"]]
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT count(*) FROM pg_stat_user_indexes WHERE relname = 't' \
             AND last_idx_scan IS NULL"
        ),
        vec![vec!["0"]]
    );
}

#[test]
fn an_index_in_another_schema_is_listed() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE SCHEMA sx");
    ok(&mut e, "CREATE TABLE sx.t2 (k int PRIMARY KEY)");
    ok(&mut e, "INSERT INTO sx.t2 SELECT generate_series(1, 50)");
    ok(&mut e, "SELECT * FROM sx.t2 WHERE k = 4");
    assert_eq!(
        rows(
            &mut e,
            "SELECT schemaname, relname, indexrelname, idx_scan FROM pg_stat_user_indexes"
        ),
        vec![vec!["sx", "t2", "t2_pkey", "1"]]
    );
}

#[test]
fn a_join_counts_one_scan_per_probe_and_a_foreign_key_check_counts_too() {
    let mut e = fixture();
    ok(&mut e, "CREATE TABLE o (k int)");
    ok(&mut e, "INSERT INTO o VALUES (1), (2), (3)");
    assert_eq!(
        rows(&mut e, "SELECT count(*) FROM o JOIN t ON t.id = o.k"),
        vec![vec!["3"]]
    );
    assert_eq!(
        usage(&mut e, "'t'").split(' ').next_back(),
        Some("t_pkey=3/3")
    );
    ok(
        &mut e,
        "CREATE TABLE r (id int PRIMARY KEY, p int REFERENCES t (id))",
    );
    // the foreign key looks its parent up; the child's own unique check
    // is not a scan, in PostgreSQL either
    ok(&mut e, "INSERT INTO r VALUES (1, 7)");
    assert_eq!(
        usage(&mut e, "'t'").split(' ').next_back(),
        Some("t_pkey=4/4")
    );
    assert_eq!(usage(&mut e, "'r'"), "r_pkey=0/0");
}

#[test]
fn the_stat_functions_answer_what_the_views_report() {
    let mut e = fixture();
    ok(&mut e, "SELECT * FROM t WHERE id = 5");
    ok(&mut e, "SELECT * FROM t WHERE id = 6");
    assert_eq!(
        rows(
            &mut e,
            "SELECT pg_stat_get_numscans('t_pkey'::regclass), \
             pg_stat_get_tuples_returned('t_pkey'::regclass), \
             pg_stat_get_tuples_fetched('t_pkey'::regclass), \
             pg_stat_get_lastscan('t_pkey'::regclass) IS NOT NULL"
        ),
        vec![vec!["2", "2", "2", "true"]]
    );
    ok(&mut e, "DELETE FROM t WHERE id > 1990");
    let view = rows(
        &mut e,
        "SELECT n_tup_ins, n_tup_del, n_live_tup, seq_scan FROM pg_stat_user_tables \
         WHERE relname = 't'",
    );
    let functions = rows(
        &mut e,
        "SELECT pg_stat_get_tuples_inserted('t'::regclass), \
         pg_stat_get_tuples_deleted('t'::regclass), \
         pg_stat_get_live_tuples('t'::regclass), pg_stat_get_numscans('t'::regclass)",
    );
    assert_eq!(view, functions);
    assert_eq!(view[0][..3], ["2000", "10", "1990"]);
    // a relation the views do not list was never touched
    assert_eq!(
        rows(
            &mut e,
            "SELECT pg_stat_get_numscans(99999), pg_stat_get_lastscan(99999) IS NULL"
        ),
        vec![vec!["0", "true"]]
    );
}

#[test]
fn a_rebuilt_index_keeps_its_count_and_a_recreated_one_starts_over() {
    let mut e = fixture();
    ok(&mut e, "SELECT * FROM t WHERE a = 7");
    ok(&mut e, "ALTER TABLE t DROP COLUMN b");
    ok(&mut e, "VACUUM t");
    assert!(usage(&mut e, "'t'").starts_with("t_a=1/1 "));
    ok(&mut e, "DROP INDEX t_a");
    ok(&mut e, "CREATE INDEX t_a ON t (a)");
    assert!(usage(&mut e, "'t'").starts_with("t_a=0/0 "));
}

fn scans(e: &mut Engine, index: &str) -> i64 {
    rows(
        e,
        &format!("SELECT idx_scan FROM pg_stat_user_indexes WHERE indexrelname = '{index}'"),
    )[0][0]
        .parse()
        .unwrap()
}

/// The statement reads `index` `n` times, by whichever path answers it.
fn counts(e: &mut Engine, index: &str, sql: &str, n: i64) {
    let before = scans(e, index);
    ok(e, sql);
    assert_eq!(scans(e, index), before + n, "{sql}");
}

fn counts_once(e: &mut Engine, index: &str, sql: &str) {
    counts(e, index, sql, 1);
}

#[test]
fn every_path_that_reads_an_index_counts_it() {
    let mut e = fixture();
    counts_once(&mut e, "t_pkey", "SELECT id FROM t ORDER BY id LIMIT 2");
    counts_once(
        &mut e,
        "t_pkey",
        "SELECT id FROM t ORDER BY id DESC LIMIT 2 OFFSET 1",
    );
    counts_once(
        &mut e,
        "t_pkey",
        "SELECT count(*) FROM t WHERE id BETWEEN 10 AND 19",
    );
    counts_once(
        &mut e,
        "t_pkey",
        "SELECT * FROM t WHERE id BETWEEN 10 AND 19",
    );
    counts_once(&mut e, "t_pkey", "SELECT * FROM t WHERE id > 1995");
    counts_once(&mut e, "t_ba", "SELECT * FROM t WHERE b = 4");
    ok(
        &mut e,
        "CREATE TABLE d (id int, doc text, j jsonb, s text, n int)",
    );
    ok(
        &mut e,
        "INSERT INTO d SELECT g, 'word' || g, ('{\"a\": ' || (g % 7) || '}')::jsonb, \
         'alphabet' || g, g \
         FROM generate_series(1, 5000) g",
    );
    ok(
        &mut e,
        "CREATE INDEX d_ts ON d USING gin (to_tsvector('simple', doc))",
    );
    ok(&mut e, "CREATE INDEX d_j ON d USING gin (j)");
    ok(&mut e, "CREATE INDEX d_s ON d USING gin (s gin_trgm_ops)");
    ok(&mut e, "CREATE INDEX d_n ON d USING brin (n)");
    counts_once(
        &mut e,
        "d_ts",
        "SELECT id FROM d WHERE to_tsvector('simple', doc) @@ to_tsquery('simple', 'word42')",
    );
    counts_once(&mut e, "d_j", "SELECT id FROM d WHERE j @> '{\"a\": 3}'");
    counts_once(&mut e, "d_s", "SELECT id FROM d WHERE s LIKE '%phabet42%'");
    counts_once(&mut e, "d_n", "SELECT count(*) FROM d WHERE n > 4900");
}

#[test]
fn writes_joins_and_the_wire_count_their_index_reads_too() {
    let mut e = fixture();
    // the row-position seeks UPDATE and DELETE take
    counts_once(
        &mut e,
        "t_pkey",
        "UPDATE t SET s = 'y' WHERE id BETWEEN 20 AND 25",
    );
    counts_once(
        &mut e,
        "t_ba",
        "UPDATE t SET s = 'y' WHERE b = 3 AND a = 13",
    );
    counts_once(
        &mut e,
        "t_pkey",
        "UPDATE t SET s = 'y' WHERE id >= 30 AND id <= 35 AND s <> 'q'",
    );
    counts_once(
        &mut e,
        "t_pkey",
        "SELECT * FROM t WHERE id >= 30 AND id <= 35 AND s <> 'q'",
    );
    counts_once(&mut e, "t_pkey", "SELECT * FROM t WHERE id IN (1, 2, 3)");
    // a walk that runs out of rows before the LIMIT is still one scan
    counts_once(&mut e, "t_pkey", "SELECT id FROM t ORDER BY id LIMIT 5000");
    ok(&mut e, "CREATE TABLE o (k int)");
    ok(&mut e, "INSERT INTO o VALUES (1), (2), (3)");
    // one probe of the key for each value the subquery gives
    counts(
        &mut e,
        "t_pkey",
        "SELECT count(*) FROM t WHERE id IN (SELECT k FROM o)",
        3,
    );
    counts_once(
        &mut e,
        "t_pkey",
        "SELECT o.k, t.s FROM o JOIN t ON t.a = o.k WHERE t.id = 2",
    );
    counts_once(
        &mut e,
        "t_pkey",
        "SELECT o.k, t.s FROM o JOIN t ON t.a = o.k WHERE t.id IN (1, 2)",
    );
    counts_once(
        &mut e,
        "t_pkey",
        "SELECT t.id FROM t JOIN o ON o.k = t.a ORDER BY t.id LIMIT 2",
    );
    // a small peer is filtered whole, through its key
    ok(&mut e, "CREATE TABLE sm (id int PRIMARY KEY, v int)");
    ok(
        &mut e,
        "INSERT INTO sm SELECT g, g FROM generate_series(1, 100) g",
    );
    counts_once(
        &mut e,
        "sm_pkey",
        "SELECT count(*) FROM o, sm WHERE sm.v = o.k AND sm.id = 2",
    );
    let before = scans(&mut e, "t_pkey");
    e.execute_readonly_select_streaming(
        "SELECT id FROM t WHERE id > 1990 ORDER BY id",
        CancelToken::none(),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(scans(&mut e, "t_pkey"), before + 1);
    // a GIN answer narrowed by a BRIN summary reads both indexes
    ok(&mut e, "CREATE TABLE d (id int, j jsonb, n int)");
    ok(
        &mut e,
        "INSERT INTO d SELECT g, ('{\"a\": ' || (g % 7) || '}')::jsonb, g \
         FROM generate_series(1, 5000) g",
    );
    ok(&mut e, "CREATE INDEX d_j ON d USING gin (j)");
    ok(&mut e, "CREATE INDEX d_n ON d USING brin (n)");
    let sql = "SELECT id FROM d WHERE j @> '{\"a\": 3}' AND n > 4900";
    let (j, n) = (scans(&mut e, "d_j"), scans(&mut e, "d_n"));
    ok(&mut e, sql);
    assert_eq!(
        (scans(&mut e, "d_j"), scans(&mut e, "d_n")),
        (j + 1, n + 1),
        "{sql}"
    );
}
