//! What the frame of a statement leaves on its handle: nothing.

use alloc::format;
use alloc::string::String;

use spg_storage::row_header::current_version;

use super::{begin, run, run_in};
use crate::{Engine, EngineError};

const FIRED: &str = "SELECT autovacuum_count FROM pg_stat_user_tables WHERE relname = 't'";
pub(super) const PANICS: &str = "planner_first_row_fetch";

/// A handle whose writes vacuum, `t` over the threshold, and what fires a
/// trigger or calls a function that writes or reads it.
pub(super) fn over_the_threshold() -> Engine {
    let mut e = Engine::new();
    for ddl in [
        "CREATE TABLE t (id int PRIMARY KEY, name text)",
        "CREATE TABLE other (i int)",
        "CREATE TABLE plain (i int)",
        "INSERT INTO t SELECT g, 'old' FROM generate_series(1, 1500) g",
        "INSERT INTO plain VALUES (1)",
        "CREATE FUNCTION wr() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN UPDATE t SET name = 'new'; PERFORM 1 / (NEW.i - 1) FROM t; RETURN NULL; END $$",
        "CREATE TRIGGER w AFTER INSERT ON other FOR EACH ROW EXECUTE FUNCTION wr()",
        "CREATE FUNCTION looks() RETURNS int LANGUAGE plpgsql VOLATILE AS $$ \
         BEGIN PERFORM 1 FROM t; RETURN 1; END $$",
    ] {
        run(&mut e, ddl);
    }
    // over the threshold whatever becomes of the statement's own rows
    e.enter_write().set_autovacuum(false);
    run(&mut e, "UPDATE t SET name = 'mid'");
    e.enter_write().set_autovacuum(true);
    e
}

fn attach_a_panic(e: &mut Engine) {
    let boom = format!("SELECT spg_injection_attach('{PANICS}', 'error:boom')");
    run(e, &boom);
}

/// A statement that failed or panicked with a vacuum of `t` due.
fn after_a_failure(sql: &str, panics: bool) {
    let mut e = over_the_threshold();
    if panics {
        attach_a_panic(&mut e);
    }
    let failed = e.enter_write().execute(sql);
    assert_eq!(
        matches!(failed, Err(EngineError::Internal(_))),
        panics,
        "{sql}: {failed:?}"
    );
    assert!(failed.is_err(), "{sql}");
    e.injection_store().detach(PANICS);
    assert_eq!(e.stmt.depth, 0, "{sql}");
    assert!(e.stmt.due.is_empty(), "{sql}: {:?}", e.stmt.due);
    assert!(e.stmt_read_view.is_none(), "{sql}");
    let calls = &e.stmt.volatile_calls;
    assert_eq!(
        calls.load(core::sync::atomic::Ordering::Relaxed),
        0,
        "{sql}"
    );
    assert_eq!(run(&mut e, FIRED), "0", "{sql}: vacuumed after a failure");
    run(&mut e, "UPDATE t SET name = 'next'");
    assert_eq!(run(&mut e, FIRED), "1", "{sql}: no vacuum after it");
    let next = "SELECT count(*) FROM t WHERE name = 'next'";
    assert_eq!(run(&mut e, next), "1500", "{sql}");
}

/// The trigger divides by zero for 1, and panics in its query for 2 when a
/// panic is attached.
fn trigger(i: i32) -> String {
    format!("WITH x AS (INSERT INTO other VALUES ({i}) RETURNING i) TABLE x")
}

#[test]
fn a_statement_that_fails_or_panics_leaves_no_frame() {
    after_a_failure(&trigger(1), false);
    after_a_failure(&trigger(2), true);
    // with the view of the statement in place, and in a volatile call
    after_a_failure(
        "WITH x AS (INSERT INTO plain VALUES (1) RETURNING i) SELECT i FROM x",
        true,
    );
    after_a_failure("UPDATE plain SET i = looks()", true);
}

/// No transaction is open: a vacuum takes every dead version, the ones a
/// statement made itself when that statement ends.
pub(super) fn nothing_holds_the_floor(e: &mut Engine, after: &str) {
    assert_eq!(e.stmt.floor.get_mut(), &u64::MAX, "{after}");
    // other tests hand out versions meanwhile
    let before = current_version();
    let floor = e.vacuum_oldest_active();
    assert!(
        (before..=current_version()).contains(&floor),
        "{after}: {floor} below {before}"
    );
    run(e, "UPDATE t SET name = 'new'");
    let dead = e.enter_read().catalog().get("t").expect("t").dead_rows();
    assert_eq!(dead, 0, "{after}");
}

#[test]
fn the_frames_floor_ends_with_the_statement() {
    let mut e = over_the_threshold();
    run(&mut e, &trigger(3));
    nothing_holds_the_floor(&mut e, "a statement");
    e.enter_write()
        .execute(&trigger(1))
        .expect_err("divides by zero");
    nothing_holds_the_floor(&mut e, "a failure");
    attach_a_panic(&mut e);
    let boom = e.enter_write().execute(&trigger(2));
    assert!(matches!(boom, Err(EngineError::Internal(_))), "{boom:?}");
    e.injection_store().detach(PANICS);
    nothing_holds_the_floor(&mut e, "a panic");
}

/// In a transaction the statement's writes carry a version of their own.
#[test]
fn a_panic_inside_a_transaction_leaves_no_floor() {
    for in_place in [false, true] {
        let mut e = over_the_threshold();
        let tx = if in_place {
            begin(&mut e, "")
        } else {
            let tx = e.alloc_tx_id();
            run_in(&mut e, tx, "BEGIN");
            tx
        };
        run_in(&mut e, tx, "INSERT INTO plain VALUES (2)");
        run_in(
            &mut e,
            tx,
            &format!("SELECT spg_injection_attach('{PANICS}', 'error:boom')"),
        );
        let boom = e.enter_write().execute_in(&trigger(2), tx);
        assert!(matches!(boom, Err(EngineError::Internal(_))), "{boom:?}");
        e.injection_store().detach(PANICS);
        // the panic may have ended the transaction already
        let _ = e.enter_write().execute_in("ROLLBACK", tx);
        nothing_holds_the_floor(&mut e, &format!("in place: {in_place}"));
    }
}
