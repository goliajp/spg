//! A dump's `COPY` under `ON_ERROR set_null` drops a bad row, not one that
//! had to wait for a transaction the caller opened on the engine itself.

use spg_embedded::{Database, EngineError, QueryResult};

fn copy(db: &mut Database, rows: &str) -> Result<usize, EngineError> {
    let sql = format!("COPY t (k) FROM stdin WITH (ON_ERROR set_null);\n{rows}");
    match db.execute_dump_statement(&sql)? {
        QueryResult::CommandOk { affected, .. } => Ok(affected),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_row_that_must_wait_ends_a_copy_past_errors() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE t (k int UNIQUE)").unwrap();
    let e = db.engine_mut();
    let other = e.alloc_tx_id();
    e.execute_in("BEGIN", other).unwrap();
    e.execute_in("INSERT INTO t VALUES (2)", other).unwrap();
    assert_eq!(copy(&mut db, "5\nx\n5\n6\n").unwrap(), 2);
    let refused = copy(&mut db, "1\n2\n3\n");
    assert!(
        matches!(refused, Err(EngineError::LockWouldBlock)),
        "{refused:?}"
    );
    db.execute("BEGIN").unwrap();
    copy(&mut db, "7\n2\n8\n").unwrap_err();
    let next = db.execute("SELECT 1");
    assert!(
        matches!(next, Err(EngineError::InFailedTransaction)),
        "{next:?}"
    );
    db.execute("ROLLBACK").unwrap();
    db.engine_mut().execute_in("ROLLBACK", other).unwrap();
    let kept = db.query("SELECT k FROM t ORDER BY k").unwrap();
    assert_eq!(kept.len(), 3, "1, 5 and 6: {kept:?}");
}

/// Refused inside a savepoint of the caller's block, the row takes none of
/// the locks the block held before it.
#[test]
fn a_refused_copy_in_a_savepoint_leaves_the_blocks_locks() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE t (k int UNIQUE)").unwrap();
    db.execute("CREATE TABLE x (k int)").unwrap();
    let e = db.engine_mut();
    let other = e.alloc_tx_id();
    e.execute_in("BEGIN", other).unwrap();
    e.execute_in("INSERT INTO t VALUES (2)", other).unwrap();
    for sql in [
        "BEGIN",
        "LOCK TABLE x IN SHARE MODE",
        "SELECT pg_advisory_xact_lock(166)",
        "SAVEPOINT a",
    ] {
        db.execute(sql).unwrap();
    }
    copy(&mut db, "1\n2\n").unwrap_err();
    db.execute("ROLLBACK TO a").unwrap();
    let held = db
        .query(
            "SELECT mode FROM pg_locks \
             WHERE granted AND (locktype = 'advisory' OR mode = 'ShareLock')",
        )
        .unwrap();
    assert_eq!(held.len(), 2, "{held:?}");
    db.execute("COMMIT").unwrap();
}

/// The caller's block waited first, so the deadlock is its to lose.
#[test]
fn a_deadlock_ends_a_copy_past_errors() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE t (k int UNIQUE)").unwrap();
    let e = db.engine_mut();
    let first = e.alloc_tx_id();
    let other = e.alloc_tx_id();
    e.set_current_session(1);
    e.execute_in("BEGIN", first).unwrap();
    e.execute_in("INSERT INTO t VALUES (3)", first).unwrap();
    e.set_current_session(0);
    db.execute("BEGIN").unwrap();
    db.execute("INSERT INTO t VALUES (8)").unwrap();
    db.execute("INSERT INTO t VALUES (3)").unwrap_err();
    let e = db.engine_mut();
    e.set_current_session(1);
    e.execute_in("ROLLBACK", first).unwrap();
    e.set_current_session(0);
    db.execute("INSERT INTO t VALUES (3)").unwrap();
    let e = db.engine_mut();
    e.set_current_session(2);
    e.execute_in("BEGIN", other).unwrap();
    e.execute_in("INSERT INTO t VALUES (2)", other).unwrap();
    e.execute_in("INSERT INTO t VALUES (3)", other).unwrap_err();
    e.set_current_session(0);
    let lost = copy(&mut db, "1\n2\n4\n").unwrap_err();
    assert_eq!(lost.to_string(), "deadlock detected");
}
