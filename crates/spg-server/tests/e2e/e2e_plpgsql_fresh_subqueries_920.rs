//! 9.2.0 — a subquery in a PL/pgSQL expression (IF, CASE, WHILE, an
//! assignment, RETURN; scalar, EXISTS, IN or a row comparison) runs when
//! the expression is evaluated, and sees what the body wrote before it,
//! as in PostgreSQL 18.6. A DO block or writing function evaluated them
//! all once before the body ran: an IF after an INSERT read the old
//! count, and a WHILE over a count never ended.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_subquery_sees_what_the_body_wrote() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE FUNCTION wf() RETURNS bigint LANGUAGE plpgsql AS $$ \
         BEGIN INSERT INTO t VALUES (10); RETURN (SELECT count(*) FROM t WHERE a = 10); END $$",
    ] {
        ok(&mut s, sql);
    }
    for (body, want) in [
        (
            "BEGIN INSERT INTO t VALUES (1); CASE (SELECT count(*) FROM t) \
             WHEN 1 THEN RAISE NOTICE 'saw 1'; ELSE RAISE NOTICE 'stale'; END CASE; END",
            vec!["saw 1"],
        ),
        (
            "BEGIN INSERT INTO t VALUES (1); IF (SELECT count(*) FROM t) = 2 \
             THEN RAISE NOTICE 'saw 2'; ELSE RAISE NOTICE 'stale'; END IF; END",
            vec!["saw 2"],
        ),
        (
            "DECLARE v bigint; BEGIN INSERT INTO t VALUES (1); \
             v := (SELECT count(*) FROM t); RAISE NOTICE '%', v; END",
            vec!["3"],
        ),
        (
            "BEGIN WHILE (SELECT count(*) FROM t) < 5 LOOP INSERT INTO t VALUES (1); END LOOP; \
             RAISE NOTICE '%', (SELECT count(*) FROM t); END",
            vec!["5"],
        ),
        (
            "DECLARE k int := 8; BEGIN INSERT INTO t VALUES (k); \
             IF EXISTS (SELECT 1 FROM t WHERE a = k) THEN RAISE NOTICE 'exists'; END IF; \
             IF k IN (SELECT a FROM t) THEN RAISE NOTICE 'in'; END IF; \
             IF NOT EXISTS (SELECT 1 FROM t WHERE a = k + 1) THEN RAISE NOTICE 'not exists'; END IF; END",
            vec!["exists", "in", "not exists"],
        ),
        (
            "DECLARE k int := 9; BEGIN INSERT INTO t VALUES (k); \
             IF (k, k) IN (SELECT a, a FROM t) THEN RAISE NOTICE 'row in'; END IF; \
             IF (k, 2) < (SELECT max(a), 3 FROM t) THEN RAISE NOTICE 'row cmp'; END IF; END",
            vec!["row in", "row cmp"],
        ),
    ] {
        let sql = format!("DO $$ {body} $$");
        let msgs = query(&mut s, &sql);
        assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
        let notes: Vec<String> = msgs
            .iter()
            .filter(|m| m.ty == b'N')
            .filter_map(|m| field(&m.body, b'M'))
            .collect();
        assert_eq!(notes, want, "{sql}");
    }
    assert_eq!(one(&mut s, "SELECT wf()"), "1");
    child.kill().unwrap();
    child.wait().unwrap();
}
