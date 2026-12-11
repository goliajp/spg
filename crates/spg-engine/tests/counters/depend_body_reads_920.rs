//! A read of pg_depend reads each SQL-standard routine body once and
//! resolves each of its calls once, not once per function in the catalog.

use spg_engine::cost_counters::{BODY_CALL_RESOLUTIONS, ROUTINE_BODY_PARSES};
use spg_engine::{Engine, QueryResult};
use std::sync::atomic::Ordering::Relaxed;

const CALLERS: u64 = 8;

#[test]
fn pg_depend_resolves_each_body_call_once() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (a int)").unwrap();
    e.execute("CREATE FUNCTION leaf(x int, y int DEFAULT 0) RETURNS int LANGUAGE sql RETURN x + y")
        .unwrap();
    for i in 1..=CALLERS {
        e.execute(&format!(
            "CREATE FUNCTION c{i}() RETURNS int LANGUAGE sql \
             BEGIN ATOMIC SELECT leaf(a) + leaf(a, {i}) FROM t; END"
        ))
        .unwrap();
    }
    let (parses, calls) = (
        ROUTINE_BODY_PARSES.load(Relaxed),
        BODY_CALL_RESOLUTIONS.load(Relaxed),
    );
    let QueryResult::Rows { rows, .. } = e
        .execute("SELECT objid FROM pg_depend WHERE refobjid = 'leaf'::regproc")
        .unwrap()
    else {
        panic!("rows");
    };
    let parses = ROUTINE_BODY_PARSES.load(Relaxed) - parses;
    let calls = BODY_CALL_RESOLUTIONS.load(Relaxed) - calls;
    if !crate::counting("pg_depend body reads", parses > 0) {
        return;
    }
    assert_eq!(rows.len() as u64, CALLERS, "each caller depends on leaf");
    // leaf's RETURN body is one of them
    assert_eq!(parses, CALLERS + 1, "each body is parsed once");
    assert_eq!(calls, 2 * CALLERS, "each call is resolved once");
}

/// information_schema.columns lists pg_depend's columns without building
/// its rows, so it parses no routine body.
#[test]
fn information_schema_columns_parses_no_routine_body() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (a int)").unwrap();
    for i in 1..=CALLERS {
        e.execute(&format!(
            "CREATE FUNCTION c{i}() RETURNS bigint LANGUAGE sql \
             BEGIN ATOMIC SELECT count(a) FROM t; END"
        ))
        .unwrap();
    }
    let parses = ROUTINE_BODY_PARSES.load(Relaxed);
    let QueryResult::Rows { rows, .. } = e
        .execute(
            "SELECT column_name FROM information_schema.columns \
             WHERE table_name = 'pg_depend'",
        )
        .unwrap()
    else {
        panic!("rows");
    };
    let parses = ROUTINE_BODY_PARSES.load(Relaxed) - parses;
    // the witness: reading pg_depend itself does parse the bodies
    let before = ROUTINE_BODY_PARSES.load(Relaxed);
    e.execute("SELECT count(*) FROM pg_depend").unwrap();
    let witness = ROUTINE_BODY_PARSES.load(Relaxed) - before;
    if !crate::counting("pg_depend body reads", witness > 0) {
        return;
    }
    assert_eq!(rows.len(), 7, "pg_depend has seven columns");
    assert_eq!(parses, 0, "no routine body is parsed");
}
