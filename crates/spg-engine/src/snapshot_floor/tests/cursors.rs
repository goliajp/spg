//! A transaction that ends in any way but a COMMIT takes its cursors along,
//! and with them what they held of the floor.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::frame::{PANICS, nothing_holds_the_floor, over_the_threshold};
use super::{REPEATABLE_READ, begin, nothing_held, run, run_in, three};
use crate::{Engine, EngineError, TxId};

const KEPT: &str = "DECLARE kept CURSOR WITH HOLD FOR SELECT i FROM other";

fn open_cursors(e: &Engine) -> Vec<String> {
    e.sess().cursors.keys().cloned().collect()
}

fn dead(e: &mut Engine) -> u64 {
    let s = e.enter_read();
    s.catalog().get("t").expect("t").dead_rows()
}

/// A block that works on a copy of the database, whose conflicts its COMMIT
/// finds.
fn begin_on_a_copy(e: &mut Engine, level: &str) -> TxId {
    let tx = e.alloc_tx_id();
    run_in(e, tx, &format!("BEGIN {level}"));
    tx
}

/// B declares a cursor, C commits `theirs`, B runs `mine`: its COMMIT fails.
fn refused_commit(level: &str, mine: &str, theirs: &str, sqlstate: &str) {
    let (_a, mut b, mut c) = three();
    for ddl in [
        "CREATE TABLE other (i int)",
        "INSERT INTO other VALUES (7)",
        "CREATE TABLE p (id int PRIMARY KEY)",
        "INSERT INTO p VALUES (1)",
        "CREATE TABLE ch (p int REFERENCES p (id))",
    ] {
        run(&mut c, ddl);
    }
    run(&mut b, KEPT);
    let tx = begin_on_a_copy(&mut b, level);
    run_in(&mut b, tx, "DECLARE cu CURSOR FOR SELECT id, name FROM t");
    run_in(
        &mut b,
        tx,
        "DECLARE young CURSOR WITH HOLD FOR SELECT i FROM other",
    );
    run(&mut c, theirs);
    run_in(&mut b, tx, mine);
    let refused = b.enter_write().execute_in("COMMIT", tx).expect_err(mine);
    assert_eq!(
        crate::sqlstate::error_to_wire(&refused).0,
        sqlstate,
        "{refused:?}"
    );
    run(&mut b, "UPDATE t SET name = 'later' WHERE id > 100");
    run(&mut b, "VACUUM t");
    assert_eq!(
        dead(&mut b),
        0,
        "{mine}: a cursor of the block holds the floor"
    );
    assert_eq!(open_cursors(&b), ["kept"], "{mine}");
    assert_eq!(run(&mut b, "FETCH ALL FROM kept"), "7");
    nothing_held(&mut b);
}

#[test]
fn a_refused_commit_closes_its_cursors() {
    refused_commit(
        REPEATABLE_READ,
        "UPDATE t SET name = 'mine' WHERE id = 9",
        "UPDATE t SET name = 'theirs' WHERE id = 9",
        "40001",
    );
}

#[test]
fn a_commit_refused_for_a_reference_closes_its_cursors() {
    refused_commit(
        REPEATABLE_READ,
        "INSERT INTO ch VALUES (1)",
        "DELETE FROM p WHERE id = 1",
        "40001",
    );
}

/// Opens a cursor, then panics in its next query.
const OPENS_AND_PANICS: &str = "DO $$ DECLARE c CURSOR FOR SELECT id, name FROM t; \
     BEGIN OPEN c; PERFORM spg_injection_attach('planner_first_row_fetch', 'error:boom'); \
     PERFORM 1 FROM t; END $$";

#[test]
fn a_panic_closes_the_cursors_of_a_block_without_a_transaction() {
    let mut e = over_the_threshold();
    run(&mut e, KEPT);
    let boom = e.enter_write().execute(OPENS_AND_PANICS);
    assert!(matches!(boom, Err(EngineError::Internal(_))), "{boom:?}");
    e.injection_store().detach(PANICS);
    run(&mut e, "UPDATE t SET name = 'next'");
    assert_eq!(dead(&mut e), 0, "the cursor of the block holds the floor");
    assert_eq!(open_cursors(&e), ["kept"]);
    nothing_holds_the_floor(&mut e, "a panic");
}

#[test]
fn a_panic_closes_the_cursors_of_the_transaction_it_ends() {
    for in_place in [false, true] {
        let mut e = over_the_threshold();
        run(&mut e, KEPT);
        let tx = if in_place {
            begin(&mut e, "")
        } else {
            begin_on_a_copy(&mut e, "")
        };
        run_in(&mut e, tx, "DECLARE cu CURSOR FOR SELECT id, name FROM t");
        let boom = e.enter_write().execute_in(OPENS_AND_PANICS, tx);
        assert!(matches!(boom, Err(EngineError::Internal(_))), "{boom:?}");
        e.injection_store().detach(PANICS);
        // the panic may have ended the transaction already
        let _ = e.enter_write().execute_in("ROLLBACK", tx);
        run(&mut e, "UPDATE t SET name = 'next'");
        assert_eq!(dead(&mut e), 0, "in place: {in_place}");
        assert_eq!(open_cursors(&e), ["kept"], "in place: {in_place}");
        nothing_holds_the_floor(&mut e, "a panic");
    }
}

/// The transactions of the handle end, and its sessions stay.
#[test]
fn an_installed_snapshot_closes_the_cursors_of_the_transactions_it_ends() {
    let (_a, mut b, mut c) = three();
    run(&mut c, "CREATE TABLE other (i int)");
    run(&mut b, KEPT);
    let tx = begin(&mut b, "");
    run_in(&mut b, tx, "DECLARE cu CURSOR FOR SELECT id, name FROM t");
    let image = c.enter_read().snapshot();
    b.enter_write().install_snapshot(&image).unwrap();
    run(&mut b, "UPDATE t SET name = 'next'");
    run(&mut b, "VACUUM t");
    assert_eq!(dead(&mut b), 0);
    assert_eq!(open_cursors(&b), ["kept"]);
    nothing_held(&mut b);
}
