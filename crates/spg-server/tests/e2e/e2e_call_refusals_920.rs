//! 9.2.0 — a CALL that matches no procedure.
//!
//! `CALL pnone(z => 1)` with no parameter `z` said "named argument "z" is
//! only valid in a function call", and no CALL refusal carried a caret.
//! PostgreSQL 18.6 says the procedure with those arguments does not exist,
//! naming a named argument as `z => integer`, and points at the name; so
//! does a CALL of a function.

use crate::common;
use crate::e2e_error_position_900::{at, open, refused, run};

#[test]
fn a_call_that_matches_nothing() {
    let dir = common::tmp_base().join(format!("spg-e2e-call-refusals-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(
        &mut s,
        "CREATE PROCEDURE pnone(int) LANGUAGE plpgsql AS $$ BEGIN RAISE NOTICE 'got %', $1; END $$",
    );
    run(
        &mut s,
        "CREATE FUNCTION ff(x int) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
    );
    let missing = |sig: &str| format!("procedure {sig} does not exist");
    for (sql, code, msg, name) in [
        (
            "CALL pnone(z => 1)",
            "42883",
            missing("pnone(z => integer)"),
            "pnone",
        ),
        (
            "CALL nosuchp(1)",
            "42883",
            missing("nosuchp(integer)"),
            "nosuchp",
        ),
        (
            "CALL pnone(1, 2)",
            "42883",
            missing("pnone(integer, integer)"),
            "pnone",
        ),
        (
            "CALL ff(1)",
            "42809",
            "ff(integer) is not a procedure".to_string(),
            "ff",
        ),
    ] {
        let (got_code, got, pos) = refused(&mut s, sql);
        assert_eq!(
            (got_code.as_str(), got.as_str()),
            (code, msg.as_str()),
            "{sql}"
        );
        assert_eq!(pos, Some(at(sql, name)), "{sql}");
    }
}
