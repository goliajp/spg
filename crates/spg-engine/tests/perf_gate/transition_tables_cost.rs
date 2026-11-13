//! A trigger reading its statement's transition tables must not cost more
//! than the statement.
//!
//! The rows a statement changed reached its triggers as SQL text, every
//! row written out as literals and parsed back for each statement the
//! trigger ran: an `UPDATE` of 40,000 rows took 4.5 times as long with an
//! AFTER STATEMENT trigger counting `new_rows` as without it, where
//! PostgreSQL 18 measures the two alike. They are now held in an internal
//! table, written once and read through a CTE naming it.
//!
//! This gate asserts the shape: with the trigger, the statement may cost
//! at most two and a half times what it costs without.

use std::time::Instant;

use spg_engine::{Engine, IMPLICIT_TX};

use super::perf_lock;

const ROWS: usize = 40_000;
const MAX_RATIO: f64 = 2.5;

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (id INT PRIMARY KEY, v INT, s TEXT)",
        "CREATE TABLE audit (n BIGINT)",
        &format!("INSERT INTO t SELECT g, g, 'row ' || g FROM generate_series(1, {ROWS}) g"),
        "CREATE FUNCTION au() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO audit SELECT count(*) FROM nr; RETURN NULL; END $$",
    ] {
        e.execute_in(sql, IMPLICIT_TX).expect(sql);
    }
    e
}

/// The best of three `UPDATE`s of every row, in seconds.
fn update_secs(e: &mut Engine) -> f64 {
    (0..3)
        .map(|_| {
            let t0 = Instant::now();
            e.execute_in("UPDATE t SET v = v + 1", IMPLICIT_TX).unwrap();
            t0.elapsed().as_secs_f64()
        })
        .fold(f64::INFINITY, f64::min)
}

#[test]
#[cfg_attr(debug_assertions, ignore = "a timing gate: release builds only")]
fn a_transition_table_costs_less_than_its_statement() {
    let _g = perf_lock();
    let mut e = engine();
    let plain = update_secs(&mut e);
    e.execute_in(
        "CREATE TRIGGER t_au AFTER UPDATE ON t REFERENCING NEW TABLE AS nr \
         FOR EACH STATEMENT EXECUTE FUNCTION au()",
        IMPLICIT_TX,
    )
    .unwrap();
    let with = update_secs(&mut e);
    let counted = e
        .execute_in("SELECT count(*), min(n) FROM audit", IMPLICIT_TX)
        .unwrap();
    assert_eq!(
        format!("{counted:?}").matches(&format!("{ROWS}")).count(),
        1,
        "each firing counted every row: {counted:?}"
    );
    let ratio = with / plain;
    eprintln!("transition tables: plain {plain:.4}s, with trigger {with:.4}s, ratio {ratio:.2}");
    assert!(
        ratio < MAX_RATIO,
        "the trigger made the UPDATE {ratio:.2}x as long"
    );
}
