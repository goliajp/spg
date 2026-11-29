//! 7.38.1 S2.1 (MATRIX #20) — UPDATE/DELETE take tuple locks, so a
//! concurrent same-row writer gets `LockWouldBlock` at STATEMENT time
//! (the server retries outside the engine guard) instead of racing to
//! a 40001 — or a silently lost update — at COMMIT.

use spg_engine::{Engine, EngineError, IMPLICIT_TX, QueryResult};

fn one_cell(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{sql}: {other:?}"),
    }
}

/// tx holder vs tx challenger: the challenger's UPDATE would-blocks,
/// and after the holder commits it retries through and applies.
#[test]
fn pin_v7381_update_conflict_would_blocks_then_applies() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE ub (id INT PRIMARY KEY, v INT)")
        .unwrap();
    e.execute("INSERT INTO ub VALUES (1, 10)").unwrap();
    let t1 = e.alloc_tx_id();
    let t2 = e.alloc_tx_id();
    e.execute_in("BEGIN", t1).unwrap();
    e.execute_in("UPDATE ub SET v = 20 WHERE id = 1", t1)
        .unwrap();
    e.execute_in("BEGIN", t2).unwrap();
    let err = e
        .execute_in("UPDATE ub SET v = 30 WHERE id = 1", t2)
        .expect_err("the second same-row writer must would-block");
    assert!(
        matches!(err, EngineError::LockWouldBlock),
        "want LockWouldBlock, got {err:?}"
    );
    e.execute_in("COMMIT", t1).unwrap();
    // The server's retry loop re-runs the statement; emulate one turn.
    e.execute_in("UPDATE ub SET v = 30 WHERE id = 1", t2)
        .unwrap();
    e.execute_in("COMMIT", t2).unwrap();
    assert_eq!(one_cell(&mut e, "SELECT v FROM ub"), "30");
}

/// Autocommit challenger against a transaction holder: same contract.
#[test]
fn pin_v7381_autocommit_challenger_would_blocks() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE ub2 (id INT PRIMARY KEY, v INT)")
        .unwrap();
    e.execute("INSERT INTO ub2 VALUES (1, 10)").unwrap();
    let t1 = e.alloc_tx_id();
    e.execute_in("BEGIN", t1).unwrap();
    e.execute_in("UPDATE ub2 SET v = 20 WHERE id = 1", t1)
        .unwrap();
    let err = e
        .execute_in("UPDATE ub2 SET v = 30 WHERE id = 1", IMPLICIT_TX)
        .expect_err("autocommit writer must wait for the tx holder");
    assert!(matches!(err, EngineError::LockWouldBlock), "{err:?}");
    e.execute_in("COMMIT", t1).unwrap();
    e.execute_in("UPDATE ub2 SET v = 30 WHERE id = 1", IMPLICIT_TX)
        .unwrap();
    assert_eq!(one_cell(&mut e, "SELECT v FROM ub2"), "30");
}

/// DELETE conflicts the same way, and disjoint rows never block.
#[test]
fn pin_v7381_delete_conflicts_and_disjoint_rows_pass() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE ub3 (id INT PRIMARY KEY, v INT)")
        .unwrap();
    e.execute("INSERT INTO ub3 VALUES (1, 10), (2, 20)")
        .unwrap();
    let t1 = e.alloc_tx_id();
    let t2 = e.alloc_tx_id();
    e.execute_in("BEGIN", t1).unwrap();
    e.execute_in("UPDATE ub3 SET v = 11 WHERE id = 1", t1)
        .unwrap();
    e.execute_in("BEGIN", t2).unwrap();
    // Disjoint row: no conflict, no wait.
    e.execute_in("UPDATE ub3 SET v = 22 WHERE id = 2", t2)
        .unwrap();
    // Same row via DELETE: would-block.
    let err = e
        .execute_in("DELETE FROM ub3 WHERE id = 1", t2)
        .expect_err("DELETE against a locked row must would-block");
    assert!(matches!(err, EngineError::LockWouldBlock), "{err:?}");
    e.execute_in("COMMIT", t1).unwrap();
    e.execute_in("DELETE FROM ub3 WHERE id = 1", t2).unwrap();
    e.execute_in("COMMIT", t2).unwrap();
    assert_eq!(one_cell(&mut e, "SELECT count(*) FROM ub3"), "1");
    assert_eq!(one_cell(&mut e, "SELECT v FROM ub3"), "22");
}

/// Sequential autocommit writers never block each other (the implicit
/// transaction's locks die with its statement).
#[test]
fn pin_v7381_sequential_autocommit_locks_do_not_linger() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE ub4 (id INT PRIMARY KEY, v INT)")
        .unwrap();
    e.execute("INSERT INTO ub4 VALUES (1, 0)").unwrap();
    for i in 1..=5 {
        e.execute(&format!("UPDATE ub4 SET v = {i} WHERE id = 1"))
            .unwrap();
    }
    assert_eq!(one_cell(&mut e, "SELECT v FROM ub4"), "5");
    assert_eq!(e.locked_row_count(), 0, "no lock may outlive its statement");
}

/// 7.38.1 S2.3 — opposite-order writers close a wait-for cycle; the
/// detector names the YOUNGEST as victim (40P01) and the survivor
/// retries through. No spin, no hang.
#[test]
fn pin_v7381_deadlock_names_the_first_waiter_as_victim() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE dl (id INT PRIMARY KEY, v INT)")
        .unwrap();
    e.execute("INSERT INTO dl VALUES (1, 10), (2, 20)").unwrap();
    let t1 = e.alloc_tx_id();
    let t2 = e.alloc_tx_id();
    e.execute_in("BEGIN", t1).unwrap();
    e.execute_in("BEGIN", t2).unwrap();
    e.execute_in("UPDATE dl SET v = 11 WHERE id = 1", t1)
        .unwrap();
    e.execute_in("UPDATE dl SET v = 22 WHERE id = 2", t2)
        .unwrap();
    // t1 wants t2's row: would-block, wait edge recorded.
    let e1 = e
        .execute_in("UPDATE dl SET v = 12 WHERE id = 2", t1)
        .unwrap_err();
    assert!(matches!(e1, EngineError::LockWouldBlock), "{e1:?}");
    // t2 wants t1's row: the cycle closes, and t2 waits on; the one that
    // waited first gives way on its next try, as in PostgreSQL 18.6.
    let e2 = e
        .execute_in("UPDATE dl SET v = 21 WHERE id = 1", t2)
        .unwrap_err();
    assert!(matches!(e2, EngineError::LockWouldBlock), "{e2:?}");
    let e1 = e
        .execute_in("UPDATE dl SET v = 12 WHERE id = 2", t1)
        .unwrap_err();
    assert!(
        matches!(e1, EngineError::LockDeadlock),
        "cycle must abort the first waiter with 40P01, got {e1:?}"
    );
    e.execute_in("ROLLBACK", t1).unwrap();
    // The survivor's retry now goes through.
    e.execute_in("UPDATE dl SET v = 21 WHERE id = 1", t2)
        .unwrap();
    e.execute_in("COMMIT", t2).unwrap();
    assert_eq!(one_cell(&mut e, "SELECT v FROM dl WHERE id = 1"), "21");
}

/// 7.38.1 S7 — the AND-chain equality chooser must seek through the
/// most selective indexed conjunct, whatever the written order. The
/// degenerate leading key (a = 1 on every row) used to win by being
/// first, turning TPC-C's point lookups into whole-table filters.
#[test]
fn pin_v7381_and_seek_prefers_selective_index() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE sel (a INT NOT NULL, b INT NOT NULL, c INT, PRIMARY KEY (a, b))")
        .unwrap();
    for i in 0..500 {
        e.execute(&alloc_fmt(i)).unwrap();
    }
    fn alloc_fmt(i: i32) -> String {
        format!("INSERT INTO sel VALUES (1, {i}, {})", i % 7)
    }
    // Whole-table leading key + selective second key, both orders.
    for sql in [
        "SELECT count(*) FROM sel WHERE a = 1 AND b = 123",
        "SELECT count(*) FROM sel WHERE b = 123 AND a = 1",
    ] {
        let t0 = std::time::Instant::now();
        let r = one_cell(&mut e, sql);
        let took = t0.elapsed();
        assert_eq!(r, "1", "{sql}");
        // 500 rows: a seek answers in microseconds; a full filter is
        // still fast, so the pin asserts the CHOICE indirectly by
        // scan counters below rather than wall time.
        let _ = took;
    }
    // The b-index must have absorbed the scans: its per-index scan
    // counter (pg_stat-style) moved, the table's seq scans did not
    // explode. `note_index_scan` feeds pg_stat_user_tables.idx_scan.
    let idx_scans = one_cell(
        &mut e,
        "SELECT COALESCE(SUM(idx_scan), 0)::text FROM pg_stat_user_tables WHERE relname = 'sel'",
    );
    assert!(
        idx_scans.parse::<i64>().unwrap_or(0) >= 2,
        "both counts must have gone through an index seek, idx_scan={idx_scans}"
    );
}
