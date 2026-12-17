//! 9.2.0 — CHECK TABLE only reads: outside a transaction it runs next to
//! other connections' statements, as CHECKSUM does, and looks at its cancel
//! token as it goes over the rows, those in memory and those a freeze moved
//! to a cold segment. The other maintenance statements hold the database.

use std::cell::Cell;

use spg_engine::{CancelToken, Engine, EngineError, IMPLICIT_TX, QueryResult};

use crate::e2e_engine_handles_920::{root, write};

fn mysql_handle(root: &mut Engine) -> Engine {
    let mut e = root.connect();
    e.set_mysql_wire_session();
    e
}

#[test]
fn check_runs_in_a_read_section_and_other_maintenance_does_not() {
    let mut r = root();
    let mut a = mysql_handle(&mut r);
    write(&mut a, "CREATE TABLE t (id int PRIMARY KEY)");
    for sql in ["CHECK TABLE t", "CHECK TABLE t, nosuch", "CHECKSUM TABLE t"] {
        let got = a.enter_read().execute(sql);
        assert!(
            matches!(got, Ok(QueryResult::Rows { .. })),
            "{sql}: {got:?}"
        );
    }
    let sent_back = |got: &Result<_, _>| matches!(got, Err(EngineError::NeedsWriteSection));
    for sql in [
        "ANALYZE TABLE t",
        "OPTIMIZE TABLE t",
        "REPAIR TABLE t",
        "FLUSH TABLES t",
    ] {
        let got = a.enter_read().execute(sql);
        assert!(sent_back(&got), "{sql}: {got:?}");
    }
    // in a transaction it commits first, which writes the database
    let tx = a.alloc_tx_id();
    a.enter_write().execute_in("BEGIN", tx).unwrap();
    let got = a.enter_read().execute_in("CHECK TABLE t", tx);
    assert!(sent_back(&got), "{got:?}");
}

const ROWS: usize = 5000;

thread_local! {
    static LOOKS: Cell<u64> = const { Cell::new(0) };
    static ALLOWED: Cell<u64> = const { Cell::new(u64::MAX) };
}

/// A clock that passes every deadline once it was read `ALLOWED` times.
fn counting_clock() -> u64 {
    LOOKS.set(LOOKS.get() + 1);
    if LOOKS.get() > ALLOWED.get() {
        u64::MAX
    } else {
        0
    }
}

/// `sql` with the clock read `allowed` times before its time is up, and how
/// often it was read. `deadline` is no other statement's.
fn run(e: &mut Engine, sql: &str, allowed: u64, deadline: u64) -> (Result<(), EngineError>, u64) {
    LOOKS.set(0);
    ALLOWED.set(allowed);
    let cancel = CancelToken::none().with_deadline(counting_clock, deadline);
    let got = e.execute_in_with_cancel(sql, IMPLICIT_TX, cancel);
    (got.map(|_| ()), LOOKS.get())
}

/// `filled` with its rows in memory or, when `frozen`, in a cold segment, and
/// `bare` without a row.
fn tables(frozen: bool) -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "CREATE TABLE bare (id INT PRIMARY KEY)",
        "CREATE TABLE filled (id INT PRIMARY KEY)",
    ] {
        e.execute(sql).unwrap();
    }
    let values: Vec<_> = (0..ROWS).map(|n| format!("({n})")).collect();
    let insert = format!("INSERT INTO filled VALUES {}", values.join(","));
    e.execute(&insert).unwrap();
    if frozen {
        let index = e.catalog().get("filled").unwrap().indices()[0].name.clone();
        let report = e.freeze_oldest_to_cold("filled", &index, ROWS).unwrap();
        assert_eq!(report.frozen_rows, ROWS);
    }
    e
}

/// The time is up two looks past those a table without rows takes.
fn is_stopped_among_the_rows(frozen: bool, deadline: u64) {
    let mut e = tables(frozen);
    let (got, looks) = run(&mut e, "CHECK TABLE bare", u64::MAX, deadline);
    assert!(got.is_ok(), "{got:?}");
    let (got, _) = run(&mut e, "CHECK TABLE filled", looks + 2, deadline + 1);
    assert!(matches!(got, Err(EngineError::Cancelled)), "{got:?}");
    let (got, _) = run(&mut e, "CHECK TABLE filled", u64::MAX, deadline + 2);
    assert!(got.is_ok(), "{got:?}");
}

#[test]
fn check_is_cancelled_among_rows_in_memory() {
    is_stopped_among_the_rows(false, 7_310_552_118_001);
}

#[test]
fn check_is_cancelled_among_frozen_rows() {
    is_stopped_among_the_rows(true, 7_310_552_118_011);
}
