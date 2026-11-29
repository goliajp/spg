//! 9.2.0 — a statement past the per-query memory budget is out of memory,
//! PostgreSQL's 53200, not a statement timeout: the budget cancels it
//! through the cancel flag a timeout uses, and the cancel was reported as
//! one, though no timeout was set.

use std::time::Duration;

use crate::common;
use crate::e2e_routine_commit_920::native;

#[test]
fn a_statement_past_the_memory_budget_is_out_of_memory() {
    let (raw, addrs) = common::ServerBuilder::new()
        .env("SPG_MAX_QUERY_BYTES", "8388608")
        .spawn();
    let _g = common::ChildGuard(raw);
    let mut n = common::connect_to(&addrs.native);
    n.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let big = native(
        &mut n,
        "SELECT count(*) FROM generate_series(1, 5000) a, generate_series(1, 5000) b",
    );
    assert!(
        big.as_ref().is_err_and(|e| e.starts_with("out of memory")),
        "{big:?}"
    );
    // inside a transaction, where a read runs as a write does
    native(&mut n, "BEGIN").unwrap();
    let big = native(
        &mut n,
        "SELECT count(*) FROM generate_series(1, 5000) a, generate_series(1, 5000) b",
    );
    assert!(
        big.as_ref().is_err_and(|e| e.starts_with("out of memory")),
        "{big:?}"
    );
    native(&mut n, "ROLLBACK").unwrap();
    // a timeout is still one
    native(&mut n, "SET statement_timeout = '200ms'").unwrap();
    let slow = native(&mut n, "SELECT pg_sleep(1)");
    assert!(
        slow.as_ref()
            .is_err_and(|e| e.contains("statement timeout")),
        "{slow:?}"
    );
}
