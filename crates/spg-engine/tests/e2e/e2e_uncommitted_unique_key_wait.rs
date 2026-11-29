//! 8.0.3 — a unique key another transaction holds uncommitted.
//!
//! PostgreSQL gives the key to its FIRST WRITER. A later writer's
//! uniqueness check sees the in-progress row and waits for its
//! transaction to end; then it fails with 23505 if that transaction
//! committed, or proceeds if it rolled back. `ON CONFLICT DO NOTHING` /
//! `DO UPDATE` wait the same way and then see the committed row.
//!
//! SPG wrote each transaction into its own shadow, where no one else
//! could see the key, and re-checked uniqueness at COMMIT. So the later
//! writer won, and the FIRST writer — already told `INSERT 0 1` — was
//! refused at COMMIT with 40001 and lost its whole transaction. Reported
//! by sentori as a 500 on ingest whenever a new fault fired on many
//! devices at once, measured against PG 18.6 with two sessions:
//!
//! ```text
//!   B's statement          PG 18.6                    SPG 8.0.2
//!   plain INSERT           B 23505, A commits         B inserts, A 40001
//!   ON CONFLICT DO NOTHING B 0 rows, A commits        B inserts, A 40001
//!   ON CONFLICT DO UPDATE  B updates A's row          B inserts, A 40001
//! ```
//!
//! The engine never parks: a waiting statement returns `LockWouldBlock`
//! and the server retries it with the engine lock released, which is
//! what these pins emulate by re-running the statement. Every expected
//! outcome is PostgreSQL 18.6's for the same two sessions.

use spg_engine::{Engine, EngineError, IMPLICIT_TX, QueryResult, TxId};

fn engine(ddl: &str) -> Engine {
    let mut e = Engine::new();
    e.execute(ddl).unwrap_or_else(|x| panic!("{ddl}: {x:?}"));
    e
}

fn cell(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join(":")
            })
            .collect::<Vec<_>>()
            .join(","),
        other => panic!("{sql}: {other:?}"),
    }
}

fn holder(e: &mut Engine, sql: &str) -> TxId {
    let a = e.alloc_tx_id();
    e.execute_in("BEGIN", a).unwrap();
    e.execute_in(sql, a)
        .unwrap_or_else(|x| panic!("{sql}: {x:?}"));
    a
}

fn waits(r: Result<QueryResult, EngineError>, what: &str) {
    match r {
        Err(EngineError::LockWouldBlock) => {}
        other => panic!("{what}: must wait for the holder, got {other:?}"),
    }
}

#[test]
fn a_plain_insert_of_a_held_key_waits_then_fails_and_the_first_writer_commits() {
    let mut e = engine("CREATE TABLE t (k int UNIQUE, n int)");
    let a = holder(&mut e, "INSERT INTO t VALUES (1, 1)");
    waits(
        e.execute_in("INSERT INTO t VALUES (1, 2)", IMPLICIT_TX),
        "B",
    );
    e.execute_in("COMMIT", a)
        .expect("the FIRST writer's COMMIT must succeed — it was told INSERT 0 1");
    let err = e
        .execute_in("INSERT INTO t VALUES (1, 2)", IMPLICIT_TX)
        .expect_err("after A commits, B's key is taken");
    assert!(
        format!("{err:?}").contains("duplicate key"),
        "B's retry must be a unique violation, got {err:?}"
    );
    assert_eq!(cell(&mut e, "SELECT k, n FROM t"), "1:1");
}

#[test]
fn do_nothing_waits_then_skips_the_row_the_holder_committed() {
    let mut e = engine("CREATE TABLE t (k int UNIQUE, n int)");
    let a = holder(&mut e, "INSERT INTO t VALUES (1, 1)");
    let b = "INSERT INTO t VALUES (1, 2) ON CONFLICT (k) DO NOTHING";
    waits(e.execute_in(b, IMPLICIT_TX), "DO NOTHING");
    e.execute_in("COMMIT", a).unwrap();
    e.execute_in(b, IMPLICIT_TX).unwrap();
    assert_eq!(cell(&mut e, "SELECT k, n FROM t"), "1:1");
}

#[test]
fn do_update_waits_then_updates_the_holders_row() {
    let mut e = engine("CREATE TABLE t (k int UNIQUE, n int)");
    let a = holder(&mut e, "INSERT INTO t VALUES (1, 1)");
    let b = "INSERT INTO t VALUES (1, 2) ON CONFLICT (k) DO UPDATE SET n = EXCLUDED.n";
    waits(e.execute_in(b, IMPLICIT_TX), "DO UPDATE");
    e.execute_in("COMMIT", a).unwrap();
    e.execute_in(b, IMPLICIT_TX).unwrap();
    assert_eq!(cell(&mut e, "SELECT k, n FROM t"), "1:2");
}

#[test]
fn a_rollback_frees_the_key() {
    let mut e = engine("CREATE TABLE t (k int UNIQUE, n int)");
    let a = holder(&mut e, "INSERT INTO t VALUES (1, 1)");
    let b = "INSERT INTO t VALUES (1, 2) ON CONFLICT (k) DO NOTHING";
    waits(e.execute_in(b, IMPLICIT_TX), "B");
    e.execute_in("ROLLBACK", a).unwrap();
    e.execute_in(b, IMPLICIT_TX).unwrap();
    assert_eq!(cell(&mut e, "SELECT k, n FROM t"), "1:2");
}

#[test]
fn a_waiter_inside_a_transaction_waits_too() {
    let mut e = engine("CREATE TABLE t (k int UNIQUE, n int)");
    let a = holder(&mut e, "INSERT INTO t VALUES (1, 1)");
    let b = e.alloc_tx_id();
    e.execute_in("BEGIN", b).unwrap();
    waits(e.execute_in("INSERT INTO t VALUES (1, 2)", b), "in-tx B");
    e.execute_in("COMMIT", a).unwrap();
    assert!(e.execute_in("INSERT INTO t VALUES (1, 2)", b).is_err());
}

/// A holds 1 and wants 2; B holds 2 and wants 1. PG breaks the cycle by
/// aborting the one that waited first (A, whose `deadlock_timeout` runs
/// out first), and the other goes on to commit both keys.
#[test]
fn two_transactions_each_holding_the_others_key_is_a_deadlock() {
    let mut e = engine("CREATE TABLE t (k int UNIQUE)");
    let a = holder(&mut e, "INSERT INTO t VALUES (1)");
    let b = holder(&mut e, "INSERT INTO t VALUES (2)");
    waits(e.execute_in("INSERT INTO t VALUES (2)", a), "A wanting 2");
    waits(
        e.execute_in("INSERT INTO t VALUES (1)", b),
        "B closing the cycle",
    );
    let again = e.execute_in("INSERT INTO t VALUES (2)", a);
    assert!(
        matches!(again, Err(EngineError::LockDeadlock)),
        "the first waiter's next try is the deadlock, got {again:?}"
    );
    e.execute_in("ROLLBACK", a).unwrap();
    e.execute_in("INSERT INTO t VALUES (1)", b)
        .expect("the survivor proceeds once the victim is gone");
    e.execute_in("COMMIT", b).unwrap();
    assert_eq!(cell(&mut e, "SELECT count(*) FROM t"), "2");
}

/// Keys are computed the way the uniqueness check computes them, so an
/// expression index collides on its expression, not on the raw column.
#[test]
fn an_expression_index_key_is_held_by_its_expression() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE u (email text)").unwrap();
    e.execute("CREATE UNIQUE INDEX u_lower ON u (LOWER(email))")
        .unwrap();
    let _a = holder(&mut e, "INSERT INTO u VALUES ('A@x.com')");
    waits(
        e.execute_in("INSERT INTO u VALUES ('a@x.com')", IMPLICIT_TX),
        "lower() collision",
    );
}

/// The adjacent shapes that must NOT wait: a different key, a table
/// with no unique rule, and a writer with the same key as its OWN
/// earlier row (which is its own business, decided by the check).
#[test]
fn nothing_waits_when_no_other_transaction_holds_the_key() {
    let mut e = engine("CREATE TABLE t (k int UNIQUE, n int)");
    let _a = holder(&mut e, "INSERT INTO t VALUES (1, 1)");
    e.execute_in("INSERT INTO t VALUES (2, 2)", IMPLICIT_TX)
        .expect("a different key does not wait");

    let mut f = engine("CREATE TABLE p (k int, n int)");
    let _a = holder(&mut f, "INSERT INTO p VALUES (1, 1)");
    f.execute_in("INSERT INTO p VALUES (1, 2)", IMPLICIT_TX)
        .expect("no unique rule, nothing to wait for");

    let mut g = engine("CREATE TABLE t (k int UNIQUE, n int)");
    let own = holder(&mut g, "INSERT INTO t VALUES (1, 1)");
    let r = g.execute_in("INSERT INTO t VALUES (1, 2)", own);
    assert!(
        !matches!(r, Err(EngineError::LockWouldBlock)),
        "a transaction never waits on itself, got {r:?}"
    );
}

/// An UPDATE that moves a row onto a key another transaction holds
/// uncommitted waits too. PG 18.6, two sessions: B waits, then 23505, and
/// both rows survive; SPG used to update at once and fail A's COMMIT.
#[test]
fn an_update_onto_a_held_key_waits_then_fails() {
    let mut e = engine("CREATE TABLE uw (id int, k int UNIQUE)");
    e.execute("INSERT INTO uw VALUES (1, 10)").unwrap();
    let a = holder(&mut e, "INSERT INTO uw VALUES (2, 20)");
    waits(
        e.execute_in("UPDATE uw SET k = 20 WHERE id = 1", IMPLICIT_TX),
        "UPDATE onto a held key",
    );
    e.execute_in("COMMIT", a)
        .expect("the first writer keeps its key");
    assert!(
        e.execute_in("UPDATE uw SET k = 20 WHERE id = 1", IMPLICIT_TX)
            .is_err()
    );
    assert_eq!(
        cell(&mut e, "SELECT id, k FROM uw ORDER BY id"),
        "1:10,2:20"
    );
}

/// 9.2.0 — a MERGE whose UPDATE moves a row onto a held key waits like a
/// plain UPDATE. PostgreSQL 18, two sessions, A inserting (2, 20) and
/// holding 1.5 s: B's `MERGE … WHEN MATCHED THEN UPDATE SET k = 20` waited
/// 1.24 s, then 23505, and both rows survive. SPG already did; pinned
/// because the wait's bookkeeping moved (uncommitted keys are claimed by
/// their holder instead of found by scanning its transaction).
#[test]
fn a_merge_update_onto_a_held_key_waits_then_fails() {
    let mut e = engine("CREATE TABLE uw (id int, k int UNIQUE)");
    e.execute("INSERT INTO uw VALUES (1, 10)").unwrap();
    let a = holder(&mut e, "INSERT INTO uw VALUES (2, 20)");
    let merge = "MERGE INTO uw USING (SELECT 1 AS id) s ON uw.id = s.id \
                 WHEN MATCHED THEN UPDATE SET k = 20";
    waits(
        e.execute_in(merge, IMPLICIT_TX),
        "MERGE UPDATE onto a held key",
    );
    e.execute_in("COMMIT", a)
        .expect("the first writer keeps its key");
    assert!(e.execute_in(merge, IMPLICIT_TX).is_err());
    assert_eq!(
        cell(&mut e, "SELECT id, k FROM uw ORDER BY id"),
        "1:10,2:20"
    );
}

/// 9.2.0 — every way a transaction can write a key makes it the key's
/// holder. The wait used to find holders by scanning each open
/// transaction's writes, which sees a key however it was written; it now
/// reads the keys their holders claimed, so a write path that did not
/// claim would let a second writer through (and fail the first at its
/// COMMIT with 40001). Each holder shape writes k = 20 and holds; a plain
/// INSERT of 20 must wait.
#[test]
fn every_write_path_holds_the_key_it_wrote() {
    let holders = [
        "INSERT INTO uw VALUES (2, 20)",
        "INSERT INTO uw SELECT 2, 20",
        "UPDATE uw SET k = 20 WHERE id = 1",
        "INSERT INTO uw VALUES (3, 10) ON CONFLICT (k) DO UPDATE SET k = 20",
        "MERGE INTO uw USING (SELECT 1 AS id) s ON uw.id = s.id \
         WHEN MATCHED THEN UPDATE SET k = 20",
        "MERGE INTO uw USING (SELECT 2 AS id) s ON uw.id = s.id \
         WHEN NOT MATCHED THEN INSERT VALUES (2, 20)",
    ];
    for h in holders {
        let mut e = engine("CREATE TABLE uw (id int, k int UNIQUE)");
        e.execute("INSERT INTO uw VALUES (1, 10)").unwrap();
        let a = holder(&mut e, h);
        waits(
            e.execute_in("INSERT INTO uw VALUES (9, 20)", IMPLICIT_TX),
            &format!("INSERT of the key `{h}` holds"),
        );
        e.execute_in("ROLLBACK", a).unwrap();
        e.execute_in("INSERT INTO uw VALUES (9, 20)", IMPLICIT_TX)
            .unwrap_or_else(|x| panic!("after `{h}` rolled back the key is free: {x:?}"));
    }
}
