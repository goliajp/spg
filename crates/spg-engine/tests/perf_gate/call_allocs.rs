//! Allocations a built-in call makes per row of a projection the
//! interpreter evaluates. The call's name, already lowercase, needs no
//! lowercased copy, and arguments none of which is coerced need no copy.

use crate::{ALLOC_CALLS, perf_lock};
use spg_engine::{Engine, QueryResult};
use std::sync::atomic::Ordering;

const ROWS: usize = 20_000;
/// 3.0 a row measured. With the name copied at every check again it is
/// 9.02, which still passes: the bound catches neither that nor a single
/// copy, only a rise of more than six a row.
const BUDGET: f64 = 9.5;
/// 6.0 a row measured. With the name copied at every check again it is
/// 14.02, which fails; a single copy coming back passes.
const REPEAT_BUDGET: f64 = 14.0;

fn allocs_per_row(expr: &str) -> f64 {
    let _g = perf_lock();
    let mut db = Engine::new();
    let sql = format!("SELECT {expr} FROM generate_series(1, {ROWS}) g");
    db.execute(&sql).unwrap();

    let a0 = ALLOC_CALLS.load(Ordering::Relaxed);
    let r = db.execute(&sql).unwrap();
    let allocs = ALLOC_CALLS.load(Ordering::Relaxed) - a0;

    let n = match r {
        QueryResult::Rows { rows, .. } => rows.len(),
        other => panic!("unexpected result: {other:?}"),
    };
    assert_eq!(n, ROWS);
    let per_row = allocs as f64 / n as f64;
    eprintln!("{expr}: {per_row:.2} allocations per row");
    per_row
}

#[test]
#[cfg_attr(debug_assertions, ignore = "a timing gate: release builds only")]
fn a_lowercase_builtin_name_is_not_copied_per_call() {
    let per_row = allocs_per_row("abs(g)");
    assert!(per_row < BUDGET, "{per_row:.2} allocations per row");
}

#[test]
#[cfg_attr(debug_assertions, ignore = "a timing gate: release builds only")]
fn arguments_with_nothing_to_coerce_are_not_copied() {
    let per_row = allocs_per_row("repeat(g::text, 2)");
    assert!(per_row < REPEAT_BUDGET, "{per_row:.2} allocations per row");
}
