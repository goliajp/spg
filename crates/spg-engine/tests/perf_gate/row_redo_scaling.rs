//! A row-redo COMMIT must cost in proportion to the rows it logs.
//!
//! The COMMIT pairs each row the transaction wrote with the row it
//! replaced, by key, to log an update rather than a delete and an insert.
//! It paired them by scanning every replaced key for each written row, so
//! an `UPDATE` of every row cost the square of the table: 10,000 rows took
//! 0.21 s and 100,000 rows 16.3 s on an arm64 Linux runner, where
//! PostgreSQL 18 takes 0.2 s for the latter.
//!
//! This gate asserts the shape: logging four times the rows may cost at
//! most eight times as much. Pairing by key is linear (four times); the
//! scan is quadratic (sixteen times).

use std::time::Instant;

use spg_engine::{Engine, IMPLICIT_TX};
use spg_storage::keyed_redo::KeyedChange;

use super::perf_lock;

const SMALL: usize = 20_000;
const LARGE: usize = 80_000;
const MAX_RATIO: f64 = 8.0;

/// The seconds a row-redo COMMIT of an `UPDATE` of every one of `rows` takes.
fn commit_secs(rows: usize) -> f64 {
    let mut e = Engine::new();
    e.execute_in("CREATE TABLE t (id INT PRIMARY KEY, v INT)", IMPLICIT_TX)
        .unwrap();
    let fill = format!("INSERT INTO t SELECT g, g FROM generate_series(1, {rows}) g");
    e.execute_in(&fill, IMPLICIT_TX).unwrap();
    let tx = e.alloc_tx_id();
    e.execute_in("BEGIN", tx).unwrap();
    e.begin_row_redo(tx);
    e.execute_in("UPDATE t SET v = v + 1", tx).unwrap();
    let t0 = Instant::now();
    e.execute_in("COMMIT", tx).unwrap();
    let secs = t0.elapsed().as_secs_f64();
    let logged = e
        .take_committed_row_changes()
        .expect("the COMMIT logged its rows");
    let updates = (logged.iter().flat_map(|t| &t.changes))
        .filter(|c| matches!(c, KeyedChange::Update { .. }))
        .count();
    assert_eq!(updates, rows, "every written row is logged as an update");
    secs
}

#[test]
#[cfg_attr(debug_assertions, ignore = "a timing gate: release builds only")]
fn a_row_redo_commit_scales_with_its_rows() {
    let _g = perf_lock();
    let small = commit_secs(SMALL);
    let large = commit_secs(LARGE);
    let ratio = large / small;
    eprintln!(
        "row redo commit: {SMALL} rows {small:.4}s, {LARGE} rows {large:.4}s, ratio {ratio:.1}"
    );
    assert!(
        ratio < MAX_RATIO,
        "{LARGE} rows cost {ratio:.1}x {SMALL} rows (linear is 4x, a scan 16x)"
    );
}
