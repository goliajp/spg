//! `Engine::copy_from_buffer` under `ON_ERROR set_null` drops a bad row,
//! not one that had to wait for another transaction: that one ends it.

use spg_engine::{Engine, EngineError, IMPLICIT_TX, QueryResult};
use spg_sql::ast::{CopyOnError, CopyOptions};

fn copy(e: &mut Engine, rows: &str) -> Result<usize, EngineError> {
    let mut options = CopyOptions::default();
    options.on_error = Some(CopyOnError::SetNull);
    match e.copy_from_buffer("t", None, &options, rows)? {
        QueryResult::CommandOk { affected, .. } => Ok(affected),
        other => panic!("{other:?}"),
    }
}

fn count(e: &mut Engine) -> usize {
    match e.execute("SELECT k FROM t").unwrap() {
        QueryResult::Rows { rows, .. } => rows.len(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_row_that_must_wait_ends_a_copy_past_errors() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (k int UNIQUE)").unwrap();
    let other = e.alloc_tx_id();
    e.execute_in("BEGIN", other).unwrap();
    e.execute_in("INSERT INTO t VALUES (2)", other).unwrap();
    assert_eq!(copy(&mut e, "5\nx\n5\n6\n").unwrap(), 2);
    let refused = copy(&mut e, "1\n2\n3\n");
    assert!(
        matches!(refused, Err(EngineError::LockWouldBlock)),
        "{refused:?}"
    );
    assert_eq!(count(&mut e), 3, "5, 6 and the 1 in front of the 2");
    e.execute("BEGIN").unwrap();
    copy(&mut e, "7\n2\n8\n").unwrap_err();
    assert!(e.is_tx_open(IMPLICIT_TX));
    let next = e.execute("SELECT 1");
    assert!(
        matches!(next, Err(EngineError::InFailedTransaction)),
        "{next:?}"
    );
    e.execute("ROLLBACK").unwrap();
    e.execute_in("ROLLBACK", other).unwrap();
    assert_eq!(count(&mut e), 3);
}

/// Refused inside a savepoint of the caller's block, the row takes none of
/// the locks the block held before it.
#[test]
fn a_refused_copy_in_a_savepoint_leaves_the_blocks_locks() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (k int UNIQUE)").unwrap();
    e.execute("CREATE TABLE x (k int)").unwrap();
    let other = e.alloc_tx_id();
    e.execute_in("BEGIN", other).unwrap();
    e.execute_in("INSERT INTO t VALUES (2)", other).unwrap();
    for sql in [
        "BEGIN",
        "LOCK TABLE x IN SHARE MODE",
        "SELECT pg_advisory_xact_lock(166)",
        "SAVEPOINT a",
    ] {
        e.execute(sql).unwrap();
    }
    copy(&mut e, "1\n2\n").unwrap_err();
    e.execute("ROLLBACK TO a").unwrap();
    let held = e.execute(
        "SELECT mode FROM pg_locks WHERE granted AND (locktype = 'advisory' OR mode = 'ShareLock')",
    );
    match held.unwrap() {
        QueryResult::Rows { rows, .. } => assert_eq!(rows.len(), 2, "{rows:?}"),
        other => panic!("{other:?}"),
    }
    e.execute("COMMIT").unwrap();
}

/// The caller's block waited first, so the deadlock is its to lose.
#[test]
fn a_deadlock_ends_a_copy_past_errors() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (k int UNIQUE)").unwrap();
    let first = e.alloc_tx_id();
    let other = e.alloc_tx_id();
    e.set_current_session(1);
    e.execute_in("BEGIN", first).unwrap();
    e.execute_in("INSERT INTO t VALUES (3)", first).unwrap();
    e.set_current_session(0);
    e.execute("BEGIN").unwrap();
    e.execute("INSERT INTO t VALUES (8)").unwrap();
    e.execute("INSERT INTO t VALUES (3)").unwrap_err();
    e.set_current_session(1);
    e.execute_in("ROLLBACK", first).unwrap();
    e.set_current_session(0);
    e.execute("INSERT INTO t VALUES (3)").unwrap();
    e.set_current_session(2);
    e.execute_in("BEGIN", other).unwrap();
    e.execute_in("INSERT INTO t VALUES (2)", other).unwrap();
    e.execute_in("INSERT INTO t VALUES (3)", other).unwrap_err();
    e.set_current_session(0);
    let lost = copy(&mut e, "1\n2\n4\n").unwrap_err();
    assert_eq!(lost.to_string(), "deadlock detected");
}
