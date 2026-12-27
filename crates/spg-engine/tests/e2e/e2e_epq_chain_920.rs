//! 9.2.0 — a READ COMMITTED statement that waited for a row follows it to
//! its newest version, however the other transaction's COMMIT landed and
//! whatever ran before the wait ended.
//!
//! Session A updates row 0 in an open transaction; session B runs
//! `UPDATE t SET v = v + 100 WHERE id = 0` and waits; A commits; B runs
//! again. PostgreSQL 18.6 answers `UPDATE 1` and ends `0:101`.
//!
//! - A third session vacuums `t` between A's COMMIT and B's second run:
//!   B's first snapshot still needs the version A replaced, so vacuum must
//!   keep it. Reclaimed, it left B nothing to follow from, and B updated
//!   nothing (`0:1`).
//! - A worked on a copy of the database and another session wrote `t`
//!   meanwhile, so A's COMMIT replays its rows onto the newer table: the
//!   link from the old version to the new is laid again there.

use spg_engine::{Engine, EngineError, QueryResult, TxId};

const AUTO: TxId = TxId(0);

fn cells(e: &mut Engine, sql: &str) -> String {
    match e.enter_read().execute_readonly(sql).expect(sql) {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join(":")
            })
            .collect::<Vec<_>>()
            .join(","),
        other => panic!("{sql}: {other:?}"),
    }
}

/// Session `id` runs `sql` in `tx` on its own handle, as the server does.
fn on(e: &mut Engine, id: u32, sql: &str, tx: TxId) -> Result<QueryResult, EngineError> {
    e.set_current_session(id);
    e.enter_write().execute_in(sql, tx)
}

/// The interleaving above; `a_in_place` is whether A writes the committed
/// table (the server's row-redo mode) or a copy, `b_in_block` whether B
/// runs in a transaction block, `between` what session C runs after A's
/// COMMIT. Returns `t` at the end.
fn interleave(a_in_place: bool, b_in_block: bool, between: &str) -> String {
    let mut root = Engine::new();
    root.detach_world();
    let (mut a, mut b, mut c) = (root.connect(), root.connect(), root.connect());
    for sql in [
        "CREATE TABLE t (id int PRIMARY KEY, v int)",
        "INSERT INTO t VALUES (0, 0), (1, 0)",
    ] {
        on(&mut a, 1, sql, AUTO).expect(sql);
    }
    let ta = a.alloc_tx_id();
    on(&mut a, 1, "BEGIN", ta).unwrap();
    if a_in_place {
        a.begin_row_redo(ta);
    }
    on(&mut a, 1, "UPDATE t SET v = v + 1 WHERE id = 0", ta).unwrap();
    let tb = if b_in_block {
        let tb = b.alloc_tx_id();
        on(&mut b, 2, "BEGIN", tb).unwrap();
        b.begin_row_redo(tb);
        tb
    } else {
        AUTO
    };
    let sql = "UPDATE t SET v = v + 100 WHERE id = 0";
    let first = on(&mut b, 2, sql, tb);
    assert!(
        matches!(first, Err(EngineError::LockWouldBlock)),
        "{first:?}"
    );
    if !a_in_place {
        on(&mut c, 3, "UPDATE t SET v = v + 10 WHERE id = 1", AUTO).unwrap();
    }
    on(&mut a, 1, "COMMIT", ta).unwrap();
    on(&mut c, 3, between, AUTO).unwrap();
    on(&mut b, 2, sql, tb).unwrap();
    if b_in_block {
        on(&mut b, 2, "COMMIT", tb).unwrap();
    }
    c.set_current_session(3);
    cells(&mut c, "SELECT id, v FROM t ORDER BY id")
}

#[test]
fn a_vacuum_during_the_wait_keeps_the_version_the_waiter_matched() {
    for b_in_block in [false, true] {
        assert_eq!(
            interleave(true, b_in_block, "VACUUM t"),
            "0:101,1:0",
            "b_in_block={b_in_block}"
        );
    }
}

#[test]
fn a_waiter_follows_a_row_a_replayed_commit_updated() {
    for b_in_block in [false, true] {
        assert_eq!(
            interleave(false, b_in_block, "SELECT 1"),
            "0:101,1:10",
            "b_in_block={b_in_block}"
        );
    }
}

/// The session's next statement is its own again, not one of the body the
/// panic left: it keeps to the rows it matched before it waited.
#[test]
fn a_statement_after_a_body_that_panicked_leaves_rows_committed_meanwhile() {
    let mut root = Engine::new();
    root.detach_world();
    let (mut a, mut b) = (root.connect(), root.connect());
    for sql in [
        "CREATE TABLE t (id int PRIMARY KEY, v int)",
        "INSERT INTO t VALUES (0, 0), (1, 0)",
    ] {
        on(&mut a, 1, sql, AUTO).expect(sql);
    }
    let boom = "SELECT spg_injection_attach('planner_first_row_fetch', 'error:boom')";
    on(&mut b, 2, boom, AUTO).unwrap();
    let left = on(&mut b, 2, "DO $$BEGIN PERFORM id FROM t; END$$", AUTO);
    assert!(matches!(left, Err(EngineError::Internal(_))), "{left:?}");
    b.injection_store().detach("planner_first_row_fetch");
    let ta = a.alloc_tx_id();
    on(&mut a, 1, "BEGIN", ta).unwrap();
    a.begin_row_redo(ta);
    on(&mut a, 1, "UPDATE t SET v = v + 1 WHERE id = 0", ta).unwrap();
    on(&mut a, 1, "INSERT INTO t VALUES (2, 0)", ta).unwrap();
    let sql = "UPDATE t SET v = v + 100";
    let first = on(&mut b, 2, sql, AUTO);
    assert!(
        matches!(first, Err(EngineError::LockWouldBlock)),
        "{first:?}"
    );
    on(&mut a, 1, "COMMIT", ta).unwrap();
    on(&mut b, 2, sql, AUTO).unwrap();
    assert_eq!(
        cells(&mut b, "SELECT id, v FROM t ORDER BY id"),
        "0:101,1:100,2:0"
    );
}

/// A statement a panic ended, sent by the prepared entry, leaves the notices
/// to the next one sent that way: what its first run raised is not sent,
/// for it runs again after its wait.
#[test]
fn a_notice_after_a_panic_is_raised_once_by_a_statement_that_waited() {
    let mut root = Engine::new();
    root.detach_world();
    let (mut a, mut b) = (root.connect(), root.connect());
    for sql in [
        "CREATE TABLE t (id int)",
        "CREATE FUNCTION say() RETURNS int LANGUAGE plpgsql AS \
         $$BEGIN RAISE NOTICE 'said'; RETURN 1; END$$",
        "SELECT pg_advisory_lock(7)",
    ] {
        on(&mut a, 1, sql, AUTO).expect(sql);
    }
    let prepared = |b: &mut Engine, sql: &str| {
        b.set_current_session(2);
        let stmt = b.enter_read().prepare(sql).expect(sql);
        let _scope = b.enter_injection_scope();
        b.enter_write().execute_prepared_in(stmt, &[], AUTO)
    };
    let boom = "SELECT spg_injection_attach('planner_first_row_fetch', 'error:boom')";
    on(&mut b, 2, boom, AUTO).unwrap();
    let left = prepared(&mut b, "SELECT id FROM t");
    assert!(matches!(left, Err(EngineError::Internal(_))), "{left:?}");
    b.injection_store().detach("planner_first_row_fetch");
    let _ = b.take_notices();
    let sql = "SELECT say() + (pg_advisory_lock(7) IS NULL)::int";
    let first = prepared(&mut b, sql);
    assert!(
        matches!(first, Err(EngineError::LockWouldBlock)),
        "{first:?}"
    );
    on(&mut a, 1, "SELECT pg_advisory_unlock(7)", AUTO).unwrap();
    prepared(&mut b, sql).unwrap();
    let said: Vec<_> = b.take_notices().into_iter().map(|n| n.message).collect();
    assert_eq!(said, ["said"]);
}
