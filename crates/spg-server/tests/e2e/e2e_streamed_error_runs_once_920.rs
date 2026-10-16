//! 9.2.0 — a streamed SELECT that fails is run once.
//!
//! An error the read path raised before the first row was taken for a
//! shape it could not stream, and the whole statement ran again on the
//! canonical path: twice the time, and every function in it called twice.
//! Only a statement that needs the write path or a lock is run again now.
//! The witness is time: a statement failing on its last row must cost
//! about what the same statement succeeding does, not twice that.

use std::time::Instant;

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, q, unique_dir};

#[test]
fn a_streamed_select_that_fails_is_not_run_again() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE g AS SELECT x FROM generate_series(1, 300000) x",
    );
    // the two alternate, so a busy machine weighs on both alike
    let time = |s: &mut std::net::TcpStream, sql: &str| {
        let t = Instant::now();
        let _ = q(s, sql);
        t.elapsed()
    };
    let (mut fine, mut failing) = (std::time::Duration::MAX, std::time::Duration::MAX);
    for _ in 0..7 {
        fine = fine.min(time(&mut s, "SELECT sum(1/(x-300001)) FROM g"));
        failing = failing.min(time(&mut s, "SELECT sum(1/(x-300000)) FROM g"));
    }
    assert_eq!(
        q(&mut s, "SELECT sum(1/(x-300000)) FROM g").unwrap_err(),
        "22012 division by zero"
    );
    assert!(
        failing.as_secs_f64() < fine.as_secs_f64() * 1.6,
        "failing {failing:?} against {fine:?}"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
