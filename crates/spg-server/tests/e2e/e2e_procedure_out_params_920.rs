//! 9.2.0 — a procedure's OUT and INOUT parameters, as on PostgreSQL 18.6:
//! a CALL passes an argument for each OUT one too, answers their values
//! as one row, and inside a PL/pgSQL body puts them back into the
//! variables it passed. SPG matched a CALL on the IN parameters alone
//! (`procedure pr(integer, unknown, unknown) does not exist`), answered
//! no row, and could not pass a body's variable to a CALL. A SQL body
//! answers them with its last statement, which must be a query.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_call_answers_and_assigns_its_out_parameters() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE PROCEDURE pr(a int, OUT b int, OUT c text) LANGUAGE plpgsql \
         AS $$ BEGIN b := a + 1; c := 'done'; END $$",
        "CREATE PROCEDURE pi(INOUT x int, y int DEFAULT 2) LANGUAGE plpgsql \
         AS $$ BEGIN x := x * y; END $$",
        "CREATE PROCEDURE ps(INOUT x int, INOUT y text) LANGUAGE sql AS $$ SELECT x + 1, y || '!' $$",
        "CREATE PROCEDURE pr2(a int, OUT b int) LANGUAGE sql AS $$ SELECT a * 2 $$",
        "CREATE PROCEDURE pz(a int, OUT b int) LANGUAGE sql AS $$ SELECT a WHERE false $$",
        "CREATE TABLE t (a int)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("CALL pr(1, NULL, NULL)", "2|done\n"),
        ("CALL pi(7)", "14\n"),
        ("CALL pi(7, 10)", "70\n"),
        ("CALL ps(1, 'a')", "2|a!\n"),
        ("CALL pr2(4, NULL)", "8\n"),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "DO $$ DECLARE v int; w text; BEGIN CALL pr(1, v, w); RAISE NOTICE '% %', v, w; \
             CALL pr(v, v, w); RAISE NOTICE '% %', v, w; END $$",
            &["2 done", "3 done"][..],
        ),
        (
            "DO $$ DECLARE v int := 5; BEGIN CALL pi(v); RAISE NOTICE '%', v; \
             CALL pi(v, 3); RAISE NOTICE '%', v; END $$",
            &["10", "30"][..],
        ),
        (
            "DO $$ DECLARE r int; BEGIN CALL pr2(6, r); RAISE NOTICE '%', r; END $$",
            &["12"][..],
        ),
    ] {
        let r = run(&mut s, sql, "");
        assert!(r.error.is_none(), "{sql}: {:?}", r.error);
        assert_eq!(r.notices, want, "{sql}");
    }
    for (sql, code, msg) in [
        (
            "CALL pr(1, NULL)",
            "42883",
            "procedure pr(integer, unknown) does not exist",
        ),
        (
            "DO $$ DECLARE w text; BEGIN CALL pr(1, 5, w); END $$",
            "42601",
            "procedure parameter \"b\" is an output parameter but corresponding argument is not writable",
        ),
        (
            "CALL pz(1, NULL)",
            "XX000",
            "procedure returned null record",
        ),
        (
            "CREATE PROCEDURE pw(a int, OUT b int) LANGUAGE sql AS $$ INSERT INTO t VALUES (a) $$",
            "42P13",
            "return type mismatch in function declared to return record",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
