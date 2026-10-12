//! 9.2.0 — PL/pgSQL's CASE statement, as PostgreSQL 18.6 runs it: with a
//! selector, evaluated once, each WHEN list is compared with it; without
//! one, each WHEN is a condition; a NULL selector matches nothing; no
//! match and no ELSE is 20000 `case not found`, which a handler catches
//! as `case_not_found`. SPG answered a syntax error.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn notices(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    let msgs = query(s, sql);
    assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
    msgs.iter()
        .filter(|m| m.ty == b'N')
        .filter_map(|m| field(&m.body, b'M'))
        .collect()
}

#[test]
fn the_case_statement_runs_one_branch() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE SEQUENCE s",
        "CREATE FUNCTION f(x int) RETURNS text LANGUAGE plpgsql AS $$ BEGIN CASE x \
         WHEN 1 THEN RETURN 'one'; WHEN 2 THEN INSERT INTO t VALUES (2); RETURN 'two'; \
         END CASE; END $$",
    ] {
        ok(&mut s, sql);
    }
    for (body, want) in [
        (
            "DECLARE v int := 2; BEGIN CASE v WHEN 1 THEN RAISE NOTICE 'one'; \
             WHEN 2, 3 THEN RAISE NOTICE 'two'; ELSE RAISE NOTICE 'other'; END CASE; END",
            vec!["two"],
        ),
        (
            "DECLARE v int := 5; BEGIN CASE WHEN v < 3 THEN RAISE NOTICE 'small'; \
             WHEN v < 10 THEN RAISE NOTICE 'mid'; END CASE; END",
            vec!["mid"],
        ),
        (
            "DECLARE v int; BEGIN CASE v WHEN 1 THEN RAISE NOTICE 'one'; \
             ELSE RAISE NOTICE 'else'; END CASE; END",
            vec!["else"],
        ),
        (
            "BEGIN CASE nextval('s') WHEN 2 THEN RAISE NOTICE 'a'; WHEN 1 THEN RAISE NOTICE 'b'; \
             ELSE RAISE NOTICE 'c'; END CASE; RAISE NOTICE '%', currval('s'); END",
            vec!["b", "1"],
        ),
        (
            "BEGIN CASE 1 WHEN 1 THEN BEGIN CASE 2 WHEN 3 THEN NULL; END CASE; \
             EXCEPTION WHEN case_not_found THEN RAISE NOTICE '% %', SQLSTATE, SQLERRM; END; \
             END CASE; END",
            vec!["20000 case not found"],
        ),
        (
            "BEGIN CASE (SELECT 2) WHEN 1 THEN NULL; WHEN (SELECT 2) THEN RAISE NOTICE 'sub'; \
             END CASE; END",
            vec!["sub"],
        ),
        (
            "DECLARE i int := 0; BEGIN LOOP i := i + 1; CASE WHEN i > 3 THEN EXIT; \
             ELSE CONTINUE; END CASE; END LOOP; RAISE NOTICE 'i=%', i; END",
            vec!["i=4"],
        ),
    ] {
        let sql = format!("DO $$ {body} $$");
        assert_eq!(notices(&mut s, &sql), want, "{sql}");
    }
    assert_eq!(one(&mut s, "SELECT f(1)"), "one");
    assert_eq!(one(&mut s, "SELECT f(2)"), "two");
    assert_eq!(one(&mut s, "SELECT count(*) FROM t"), "1");
    for sql in [
        "SELECT f(3)",
        "DO $$ DECLARE v int := 50; BEGIN CASE WHEN v < 3 THEN NULL; END CASE; END $$",
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("20000"), "{sql}");
        assert_eq!(
            field(&e.body, b'M').as_deref(),
            Some("case not found"),
            "{sql}"
        );
        let hint = Some("CASE statement is missing ELSE part.");
        assert_eq!(field(&e.body, b'H').as_deref(), hint, "{sql}");
        let context = field(&e.body, b'W').unwrap_or_default();
        assert!(context.ends_with("line 1 at CASE"), "{sql}: {context}");
    }
    // a branch's assignment names a known variable, checked at CREATE
    let msgs = query(
        &mut s,
        "CREATE FUNCTION u() RETURNS int LANGUAGE plpgsql AS $$ \
         BEGIN CASE WHEN true THEN zz := 1; END CASE; RETURN 1; END $$",
    );
    let e = msgs.iter().find(|m| m.ty == b'E').unwrap();
    let msg = Some("\"zz\" is not a known variable");
    assert_eq!(field(&e.body, b'M').as_deref(), msg);
    child.kill().unwrap();
    child.wait().unwrap();
}
