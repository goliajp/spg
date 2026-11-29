//! 9.2.0 — `pg_sleep` sleeps on the native protocol too, with no engine
//! lock held, and a statement timeout cancels it, as PostgreSQL 18.6's
//! does. The native protocol answered it at once: the engine books the
//! sleep for its host, and that host never served it.

use std::time::{Duration, Instant};

use crate::common;
use crate::e2e_routine_commit_920::native;

#[test]
fn pg_sleep_sleeps_on_the_native_protocol() {
    let (raw, addrs) = common::ServerBuilder::new().spawn();
    let _g = common::ChildGuard(raw);
    let mut n = common::connect_to(&addrs.native);
    n.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let began = Instant::now();
    native(&mut n, "SELECT pg_sleep(1)").unwrap();
    assert!(
        began.elapsed() >= Duration::from_millis(950),
        "{:?}",
        began.elapsed()
    );
    // inside a transaction, where a read runs as a write does
    native(&mut n, "BEGIN").unwrap();
    let began = Instant::now();
    native(&mut n, "SELECT pg_sleep(1)").unwrap();
    assert!(
        began.elapsed() >= Duration::from_millis(950),
        "{:?}",
        began.elapsed()
    );
    native(&mut n, "COMMIT").unwrap();
    native(&mut n, "SET statement_timeout = '300ms'").unwrap();
    let began = Instant::now();
    let cut = native(&mut n, "SELECT pg_sleep(2)");
    assert!(
        cut.as_ref().is_err_and(|e| e.contains("statement timeout")),
        "{cut:?}"
    );
    assert!(
        began.elapsed() < Duration::from_millis(1500),
        "{:?}",
        began.elapsed()
    );
}
