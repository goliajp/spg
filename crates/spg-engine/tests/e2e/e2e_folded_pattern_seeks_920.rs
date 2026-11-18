//! A LIKE pattern written with its type (`'%x%'::text`) is evaluated ahead
//! of the scan and keeps that type; a trigram index still answers it.
//! Under MySQL a folded cast still compares across types, as MySQL 9.7
//! compares `n IN (2, CAST('1' AS CHAR))`.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn a_typed_pattern_reads_the_trigram_index() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE d (id int, s text)",
        "INSERT INTO d SELECT g, 'alphabet' || g FROM generate_series(1, 5000) g",
        "CREATE INDEX d_s ON d USING gin (s gin_trgm_ops)",
    ] {
        rows_or_ok(&mut e, sql);
    }
    let scans = |e: &mut Engine| {
        rows(
            e,
            "SELECT idx_scan FROM pg_stat_user_indexes WHERE indexrelname = 'd_s'",
        )
    };
    for sql in [
        "SELECT id FROM d WHERE s LIKE '%phabet4242%'::text",
        "SELECT id FROM d WHERE s LIKE '%phabet' || '4242%'",
    ] {
        let before: i64 = scans(&mut e)[0].parse().unwrap();
        assert_eq!(rows(&mut e, sql), ["4242"], "{sql}");
        assert_eq!(scans(&mut e), [(before + 1).to_string()], "{sql}");
    }
}

fn rows_or_ok(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

#[test]
fn mysql_compares_a_folded_cast_across_types() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "CREATE TABLE td (n int, s text)",
        "INSERT INTO td VALUES (1, '1')",
    ] {
        rows_or_ok(&mut e, sql);
    }
    for sql in [
        "SELECT n FROM td WHERE n = CAST('1' AS CHAR)",
        "SELECT n FROM td WHERE n IN (2, CAST('1' AS CHAR))",
        "SELECT n FROM td WHERE s = CAST(1 AS CHAR)",
    ] {
        assert_eq!(rows(&mut e, sql), ["1"], "{sql}");
    }
}
