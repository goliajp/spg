//! A range comparison on a column whose type takes no collation reads
//! the cell in place, whatever the database collates as.
//!
//! Under a locale database collation every `<`, `<=`, `>`, `>=` in a
//! WHERE was handed that collation, integers and dates included, and so
//! left the in-place compare for the step that folds and collates text.
//! `=` was never affected, which is how `id > 1999000` came to cost three
//! times `v = 96` on the same two million rows.
//!
//! Two such comparisons joined by AND or OR, which is also what `BETWEEN`
//! becomes, are decided off the row as well.

use spg_engine::eval::compiled::STEP_VM_FASTPRED_FIRE;
use spg_engine::{Engine, QueryResult};
use std::sync::atomic::Ordering::Relaxed;

const ROWS: u64 = 50;

fn fired(e: &mut Engine, sql: &str) -> u64 {
    let before = STEP_VM_FASTPRED_FIRE.load(Relaxed);
    e.execute(sql).unwrap();
    STEP_VM_FASTPRED_FIRE.load(Relaxed) - before
}

#[test]
fn a_range_on_a_non_text_column_compares_in_place_under_a_locale() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    e.set_database_collation("en_US.UTF-8")
        .expect("the shipped collation");
    e.execute("CREATE TABLE r (i INT, b BIGINT, n NUMERIC, d DATE, t TEXT)")
        .unwrap();
    e.execute(
        "INSERT INTO r SELECT g, g, g, DATE '2026-01-01' + g, g::text \
         FROM generate_series(1, 50) g",
    )
    .unwrap();
    let eq = fired(&mut e, "SELECT count(*) FROM r WHERE i = 7");
    if !crate::counting("range scan", eq > 0) {
        return;
    }
    assert_eq!(eq, ROWS);
    for sql in [
        "SELECT count(*) FROM r WHERE i > 7",
        "SELECT count(*) FROM r WHERE b <= 7",
        "SELECT count(*) FROM r WHERE n >= 7",
        "SELECT count(*) FROM r WHERE d < DATE '2026-01-08'",
    ] {
        assert_eq!(fired(&mut e, sql), ROWS, "{sql}");
    }
    // the control: a text column does take the locale, and its ordering
    // stays with the collating step
    assert_eq!(fired(&mut e, "SELECT count(*) FROM r WHERE t > '7'"), 0);
    // and the answers are PostgreSQL 18.6's in an `en_US.utf8` database
    let QueryResult::Rows { rows, .. } = e
        .execute(
            "SELECT (SELECT count(*) FROM r WHERE i > 7), \
                    (SELECT count(*) FROM r WHERE b <= 7), \
                    (SELECT count(*) FROM r WHERE n >= 7), \
                    (SELECT count(*) FROM r WHERE d < DATE '2026-01-08'), \
                    (SELECT count(*) FROM r WHERE t > '7')",
        )
        .unwrap()
    else {
        panic!("rows expected");
    };
    let got: Vec<String> = rows[0]
        .values
        .iter()
        .map(spg_engine::eval::value_to_text)
        .collect();
    assert_eq!(got, ["43", "7", "44", "6", "2"]);
}

#[test]
fn two_comparisons_joined_by_and_or_or_are_decided_in_place() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    e.execute("CREATE TABLE p (i INT, b BIGINT, n NUMERIC, t TEXT)")
        .unwrap();
    e.execute(
        "INSERT INTO p SELECT g, nullif(g % 7, 0), g * 1.5, g::text \
         FROM generate_series(1, 50) g",
    )
    .unwrap();
    let probe = fired(&mut e, "SELECT count(*) FROM p WHERE i > 10 AND b < 4");
    if !crate::counting("comparison pair", probe > 0) {
        return;
    }
    assert_eq!(probe, ROWS);
    for sql in [
        "SELECT count(*) FROM p WHERE i BETWEEN 5 AND 20",
        "SELECT count(*) FROM p WHERE i < 3 OR b = 6",
        "SELECT count(*) FROM p WHERE b <> 3 OR i >= 49",
        "SELECT count(*) FROM p WHERE n > 30 AND i <= 30",
    ] {
        assert_eq!(fired(&mut e, sql), ROWS, "{sql}");
    }
    // the control: a NOT over the pair is another shape
    assert_eq!(
        fired(
            &mut e,
            "SELECT count(*) FROM p WHERE NOT (b > 2 AND i < 20)"
        ),
        0
    );
    // the answers, NULLs in `b` included, are PostgreSQL 18.6's
    let QueryResult::Rows { rows, .. } = e
        .execute(
            "SELECT (SELECT count(*) FROM p WHERE i > 10 AND b < 4), \
                    (SELECT count(*) FROM p WHERE i BETWEEN 5 AND 20), \
                    (SELECT count(*) FROM p WHERE i < 3 OR b = 6), \
                    (SELECT count(*) FROM p WHERE b <> 3 OR i >= 49), \
                    (SELECT count(*) FROM p WHERE n > 30 AND i <= 30), \
                    (SELECT count(*) FROM p WHERE NOT (b > 2 AND i < 20))",
        )
        .unwrap()
    else {
        panic!("rows expected");
    };
    let got: Vec<String> = rows[0]
        .values
        .iter()
        .map(spg_engine::eval::value_to_text)
        .collect();
    assert_eq!(got, ["16", "16", "9", "37", "10", "37"]);
    // and a pair PostgreSQL refuses is still refused
    let err = e
        .execute("SELECT count(*) FROM p WHERE i > 1 AND t > 5")
        .unwrap_err()
        .to_string();
    assert!(err.contains("operator does not exist"), "{err}");
}
