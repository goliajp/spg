//! A SELECT whose text does not say that it writes or locks rows: spaced or
//! quoted unusually, or through a function it calls.

use std::net::TcpStream;

use crate::common::wal_record_bytes;
use crate::e2e_bound_writing_selects_920::{SETUP, STATE, open_as, simple, try_bound, try_simple};
use crate::e2e_table_locks_920::unique_dir;
use crate::e2e_wal_quarantine_visible_920::start_logged;

/// The clause is one wherever the text breaks between its words, in both
/// protocols: a read's road takes no lock and answered the row.
#[test]
fn a_row_lock_is_taken_however_the_clause_is_spaced() {
    let dir = unique_dir();
    let (_guard, pg, _) = start_logged(&dir, &dir.join("start-1.log"), &[]);
    let (mut a, mut b) = (open_as(&pg, "bench"), open_as(&pg, "bench"));
    simple(&mut a, "CREATE TABLE t (id int, v int)");
    simple(&mut a, "INSERT INTO t VALUES (1, 10)");
    simple(&mut a, "BEGIN");
    simple(&mut a, "SELECT v FROM t WHERE id = 1 FOR UPDATE");
    let refused = Err("55P03 could not obtain lock on row in relation \"t\"".to_string());
    let mut wrong = Vec::new();
    for sql in [
        "SELECT v FROM t WHERE id = 1\nFOR UPDATE NOWAIT",
        "SELECT v FROM t WHERE id = 1  FOR  UPDATE  NOWAIT",
        "SELECT v FROM t WHERE (id = 1)FOR UPDATE NOWAIT",
        "SELECT v FROM t WHERE id = 1 -- one\nFOR /* no other */ UPDATE NOWAIT",
        "SELECT v FROM t WHERE id = 1\n\tFOR NO\nKEY  UPDATE NOWAIT",
        "SELECT v FROM t WHERE id = 1\nfor share nowait",
        "SELECT v FROM t WHERE id = 1\nFOR KEY\tSHARE NOWAIT",
        "SELECT v FROM (SELECT v FROM t WHERE id = 1\nFOR UPDATE NOWAIT) q",
        "SELECT v FROM (SELECT v FROM t WHERE id = 1 FOR  SHARE NOWAIT) q",
    ] {
        for (road, got) in [
            ("prepared", try_bound(&mut b, sql, &[])),
            ("plain", try_simple(&mut b, sql)),
        ] {
            if got != refused {
                wrong.push(format!("{road} {sql:?} answered {got:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A function that draws from a sequence, a CALL that answers a row and a
/// COPY of a write, each directly after a call that writes, are there
/// after a crash. (A plain query forgets what the one before it called.)
#[test]
fn what_follows_a_writing_call_is_there_after_a_crash() {
    let dir = unique_dir();
    let (guard, pg, _) = start_logged(&dir, &dir.join("start-1.log"), &[]);
    let mut s = open_as(&pg, "bench");
    let mut states = Vec::new();
    for (i, (sql, left)) in AFTER_A_CALL.iter().enumerate() {
        for block in [false, true] {
            let n = (2 * i + usize::from(block)).to_string();
            for q in SETUP.iter().chain(AFTER_SETUP) {
                simple(&mut s, &q.replace('#', &n));
            }
            let sql = sql.replace('#', &n);
            if block {
                simple(&mut s, "BEGIN");
            }
            try_bound(&mut s, &format!("SELECT f{n}($1::int)"), &["7"]).unwrap();
            try_bound(&mut s, &sql, &[]).unwrap_or_else(|e| panic!("{sql} block={block}: {e}"));
            if block {
                simple(&mut s, "COMMIT");
            }
            states.push((STATE.replace('#', &n), *left, sql, block));
        }
    }
    let mut wrong = Vec::new();
    let mut check = |s: &mut TcpStream, when: &str| {
        for (state, want, sql, block) in &states {
            let got = simple(s, state);
            if got != [*want] {
                wrong.push(format!(
                    "{when}: {sql} block={block} left {got:?}, not {want}"
                ));
            }
        }
    };
    check(&mut s, "live");
    drop((s, guard));
    let (_guard, pg, _) = start_logged(&dir, &dir.join("start-2.log"), &[]);
    check(&mut open_as(&pg, "bench"), "after a crash");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

const AFTER_SETUP: &[&str] = &[
    "CREATE FUNCTION dr#() RETURNS bigint LANGUAGE sql AS $$ SELECT nextval('s#') $$",
    "CREATE PROCEDURE io#(INOUT x int) LANGUAGE plpgsql AS \
     $$ BEGIN INSERT INTO k# VALUES (x); x := x + 1; END $$",
];

const AFTER_A_CALL: &[(&str, &str)] = &[
    ("SELECT dr#()", "1:10 2:20|7|1|t"),
    ("CALL io#(8)", "1:10 2:20|7 8|1|f"),
    (
        "COPY (INSERT INTO t# VALUES (3, 30) RETURNING v) TO STDOUT",
        "1:10 2:20 3:30|7|1|f",
    ),
];

/// Without parameters or a block: the read's road refuses each and it runs
/// again, though its text does not say that it writes.
#[test]
fn a_call_that_ran_again_is_there_after_a_crash() {
    let calls = [
        ("SELECT nextval ('s#')", "1|t"),
        ("SELECT nextval\n/* next */('s#')", "1|t"),
        ("SELECT \"nextval\"('s#')", "1|t"),
        ("SELECT pg_catalog . setval ('s#', 50)", "50|t"),
        ("VALUES (nextval ('s#'))", "1|t"),
        ("SELECT id FROM t# WHERE id = nextval ('s#')", "2|t"),
        ("SELECT dr#()", "1|t"),
        ("SELECT * FROM dr#()", "1|t"),
        ("SELECT ds#()", "60|t"),
    ];
    let dir = unique_dir();
    let (guard, pg, _) = start_logged(&dir, &dir.join("start-1.log"), &[]);
    let mut s = open_as(&pg, "bench");
    let set = "CREATE FUNCTION ds#() RETURNS bigint LANGUAGE sql AS $$ SELECT setval('s#', 60) $$";
    for (i, (sql, _)) in calls.iter().enumerate() {
        let n = i.to_string();
        for q in SETUP.iter().chain(AFTER_SETUP).chain(&[set]) {
            simple(&mut s, &q.replace('#', &n));
        }
        try_bound(&mut s, &sql.replace('#', &n), &[]).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    let mut wrong = Vec::new();
    let mut check = |s: &mut TcpStream, when: &str| {
        for (i, (sql, want)) in calls.iter().enumerate() {
            let got = simple(s, &format!("SELECT last_value, is_called FROM s{i}"));
            if got != [*want] {
                wrong.push(format!("{when}: {sql:?} left {got:?}, not {want}"));
            }
        }
    };
    check(&mut s, "live");
    // and a read that runs again is not logged
    simple(&mut s, "SET synchronous_commit = on");
    let bytes = || wal_record_bytes(&dir.join("d.wal"));
    let before = bytes();
    for sql in ["SELECT currval ('s0')", "SELECT lastval ()"] {
        try_bound(&mut s, sql, &[]).unwrap();
    }
    assert_eq!(bytes(), before, "a read was logged");
    drop((s, guard));
    let (_guard, pg, _) = start_logged(&dir, &dir.join("start-2.log"), &[]);
    check(&mut open_as(&pg, "bench"), "after a crash");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
