//! What a statement allocates more, per row it changed, when its trigger
//! reads the rows: they are the statement's own, moved into the table the
//! trigger reads, not copied for each step on the way there. PostgreSQL
//! 18.6 takes no longer with such a trigger than without.

use std::sync::atomic::Ordering;

use spg_engine::{Engine, IMPLICIT_TX};

use crate::{ALLOC_CALLS, perf_lock};

const ROWS: usize = 20_000;
/// Every row here holds a text, so one more copy of a row is two
/// allocations. 1.8 a row measured, and 6.8 for rows a foreign key's action
/// wrote, whose old and new the checks read too.
const BUDGET: f64 = 2.5;
const KEY_BUDGET: f64 = 7.5;

/// The allocations `write` makes with `body` as its trigger's, `refer`
/// naming what it reads.
fn allocs((on, before): (&str, bool), refer: &str, body: &str, write: &str) -> f64 {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (id INT PRIMARY KEY, v INT, s TEXT)",
        "CREATE TABLE c (id INT PRIMARY KEY, t INT REFERENCES t ON UPDATE CASCADE, s TEXT)",
        "CREATE TABLE audit (n BIGINT)",
        &format!("INSERT INTO t SELECT g, g, 'row ' || g FROM generate_series(1, {ROWS}) g"),
        &format!(
            "INSERT INTO c SELECT g, CASE WHEN g > 9 THEN g END, 'row ' || g \
             FROM generate_series(1, {ROWS}) g"
        ),
        &format!(
            "CREATE FUNCTION au() RETURNS trigger LANGUAGE plpgsql AS \
             $$ DECLARE k BIGINT; BEGIN {body} RETURN NULL; END $$"
        ),
        "CREATE FUNCTION bf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
        &format!(
            "CREATE TRIGGER au AFTER UPDATE ON {on} {refer} \
             FOR EACH STATEMENT EXECUTE FUNCTION au()"
        ),
    ] {
        e.execute_in(sql, IMPLICIT_TX).expect(sql);
    }
    if before {
        let sql = "CREATE TRIGGER bf BEFORE UPDATE ON t FOR EACH ROW EXECUTE FUNCTION bf()";
        e.execute_in(sql, IMPLICIT_TX).expect(sql);
    }
    // what a process works out once is worked out by then
    e.execute_in(write, IMPLICIT_TX).expect(write);
    let a0 = ALLOC_CALLS.load(Ordering::Relaxed);
    e.execute_in(write, IMPLICIT_TX).expect(write);
    (ALLOC_CALLS.load(Ordering::Relaxed) - a0) as f64
}

/// How many more a row than with the body `none`, which reads no row the
/// statement changed.
fn more_per_row(on: (&str, bool), refer: &str, (body, none): (&str, &str), write: &str) -> f64 {
    let none = allocs(on, "", none, write);
    let read = allocs(on, refer, body, write);
    let more = (read - none) / ROWS as f64;
    eprintln!("{on:?} {refer} {body}: {more:.2} more allocations a row");
    more
}

const NEW: &str = "REFERENCING NEW TABLE AS nr";
const COUNT: (&str, &str) = (
    "INSERT INTO audit SELECT count(*) FROM nr;",
    "INSERT INTO audit SELECT 1;",
);
const SET: &str = "UPDATE t SET v = v + 1";

#[test]
#[cfg_attr(debug_assertions, ignore = "a cost gate: release builds only")]
fn a_statement_in_the_body_reads_the_rows_without_a_copy() {
    let _g = perf_lock();
    let more = more_per_row(("t", false), NEW, COUNT, SET);
    assert!(more < BUDGET, "{more:.2} more allocations a row");
}

#[test]
#[cfg_attr(debug_assertions, ignore = "a cost gate: release builds only")]
fn a_query_in_the_body_reads_the_rows_without_a_copy() {
    let _g = perf_lock();
    let none = "k := (SELECT count(*) FROM c);";
    // read in place, and through a table of its own
    for read in [
        "k := (SELECT count(*) FROM nr);",
        "k := (SELECT (SELECT count(*) FROM nr) + (SELECT count(*) FROM nr));",
    ] {
        let more = more_per_row(("t", false), NEW, (read, none), SET);
        assert!(more < BUDGET, "{more:.2} more allocations a row");
    }
}

#[test]
#[cfg_attr(debug_assertions, ignore = "a cost gate: release builds only")]
fn rows_written_one_by_one_are_read_without_a_copy() {
    let _g = perf_lock();
    let more = more_per_row(("t", true), NEW, COUNT, SET);
    assert!(more < BUDGET, "{more:.2} more allocations a row");
}

#[test]
#[cfg_attr(debug_assertions, ignore = "a cost gate: release builds only")]
fn rows_a_foreign_keys_action_wrote_are_kept_once() {
    let _g = perf_lock();
    let write = "UPDATE t SET id = id + 100000";
    let more = more_per_row(("c", false), NEW, COUNT, write);
    assert!(more < KEY_BUDGET, "{more:.2} more allocations a row");
}
