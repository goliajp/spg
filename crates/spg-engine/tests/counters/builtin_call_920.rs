//! Work a built-in call did on every row though its answer could not
//! depend on the row: scanning all of `pg_proc` for the overloads of a
//! call whose arguments are all literals, asking whether the role is a
//! superuser for a function nothing can refuse, and looking the name up
//! among pgvector's functions for arguments that need no type chosen,
//! finding a compiled call's built-in by its name, and calling a
//! function of constants once per row of a projection.

use spg_engine::Engine;
use spg_engine::cost_counters::{
    BUILTIN_ACL_CHECKS, BUILTIN_NAME_LOOKUPS, PGVECTOR_NAME_LOOKUPS, PROC_ROWS_READ,
};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;

fn moved(counter: &AtomicU64, e: &mut Engine, sql: &str) -> u64 {
    let before = counter.load(Relaxed);
    e.execute(sql).unwrap();
    counter.load(Relaxed) - before
}

#[test]
fn a_literal_call_reads_only_the_proc_rows_of_its_name() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    let read = moved(&PROC_ROWS_READ, &mut e, "SELECT lower('Y')");
    if !crate::counting("proc rows", read > 0) {
        return;
    }
    // pg_proc has a few rows named lower, and over a thousand in all
    assert!(read < 60, "read {read} pg_proc rows for one call");
}

#[test]
fn only_a_function_a_list_could_refuse_is_checked_for_execute() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (id INT)").unwrap();
    e.execute("INSERT INTO t SELECT g FROM generate_series(1, 200) g")
        .unwrap();
    let c = &BUILTIN_ACL_CHECKS;

    let open = moved(c, &mut e, "SELECT abs(id) FROM t");
    e.execute("REVOKE EXECUTE ON FUNCTION abs(integer) FROM PUBLIC")
        .unwrap();
    let listed = moved(c, &mut e, "SELECT abs(id) FROM t");
    if !crate::counting("builtin acl", listed > 0) {
        return;
    }
    assert_eq!(open, 0, "no list names abs, nothing to check");
}

#[test]
fn typed_arguments_choose_no_pgvector_overload() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    let c = &PGVECTOR_NAME_LOOKUPS;

    // the literal sits beside a row value, so the call is neither folded
    // to a constant nor one of the case functions the collation answers
    let untyped = moved(
        c,
        &mut e,
        "SELECT left('Yy', g) FROM generate_series(1, 200) g",
    );
    let typed = moved(c, &mut e, "SELECT abs(g) FROM generate_series(1, 200) g");
    if !crate::counting("pgvector lookups", typed > 0) {
        return;
    }
    // the uninstalled-extension check asks once a call; the overload
    // choice asks only for an untyped literal or a NULL
    assert!(typed <= 210, "{typed} lookups for 200 typed calls");
    assert!(untyped > typed, "an untyped literal still asks ({untyped})");
}

#[test]
fn a_compiled_call_finds_its_builtin_once_a_statement() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (id INT)").unwrap();
    e.execute("INSERT INTO t SELECT g FROM generate_series(1, 200) g")
        .unwrap();
    let looked_up = moved(
        &BUILTIN_NAME_LOOKUPS,
        &mut e,
        "SELECT count(*) FROM t WHERE abs(id) > 100",
    );
    if !crate::counting("builtin name lookups", looked_up > 0) {
        return;
    }
    assert!(looked_up < 20, "{looked_up} lookups over 200 rows");
}

#[test]
fn a_constant_call_in_a_series_projection_runs_once() {
    let _one_at_a_time = crate::one_at_a_time();
    let mut e = Engine::new();
    let looked_up = moved(
        &BUILTIN_NAME_LOOKUPS,
        &mut e,
        "SELECT repeat('y', 2) FROM generate_series(1, 200) g",
    );
    if !crate::counting("builtin name lookups", looked_up > 0) {
        return;
    }
    assert!(looked_up < 20, "{looked_up} lookups over 200 rows");
}
