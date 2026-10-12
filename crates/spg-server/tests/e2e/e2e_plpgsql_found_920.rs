//! 9.2.0 — PL/pgSQL's FOUND and PERFORM, as PostgreSQL 18.6 runs them: a
//! body starts with FOUND false; PERFORM, SELECT INTO, INSERT, UPDATE,
//! DELETE and RETURN QUERY set it to whether a row was met, a FOR or
//! FOREACH loop to whether it ran once, at its end; DDL leaves it. A
//! function that PERFORMs runs, its query only reading. SPG refused such a
//! function, and FOUND did not exist until a SELECT INTO made it.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn found_follows_the_last_statement() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int)",
        "INSERT INTO t VALUES (1), (2)",
        "CREATE FUNCTION fq() RETURNS int LANGUAGE plpgsql AS $$ \
         BEGIN PERFORM * FROM t; RETURN 2; END $$",
        "CREATE FUNCTION ff() RETURNS text LANGUAGE plpgsql AS $$ DECLARE n int; \
         BEGIN PERFORM * FROM t WHERE a > 9; GET DIAGNOSTICS n = ROW_COUNT; \
         RETURN FOUND::text || n; END $$",
        "CREATE FUNCTION rqf() RETURNS SETOF int LANGUAGE plpgsql AS $$ \
         BEGIN RETURN QUERY SELECT 1 WHERE false; IF NOT FOUND THEN RETURN NEXT 9; END IF; \
         RETURN QUERY SELECT 2; IF FOUND THEN RETURN NEXT 3; END IF; END $$",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT fq()"), "2");
    assert_eq!(one(&mut s, "SELECT ff()"), "false0");
    assert_eq!(
        one(&mut s, "SELECT string_agg(r::text, ',') FROM rqf() r"),
        "9,2,3"
    );
    for (body, want) in [
        ("BEGIN RAISE NOTICE '%', FOUND; END", vec!["f"]),
        (
            "BEGIN PERFORM * FROM t WHERE a > 9; RAISE NOTICE '%', FOUND; \
             PERFORM * FROM t; RAISE NOTICE '%', FOUND; END",
            vec!["f", "t"],
        ),
        (
            "BEGIN UPDATE t SET a = a WHERE a > 9; RAISE NOTICE '%', FOUND; \
             UPDATE t SET a = a; RAISE NOTICE '%', FOUND; \
             DELETE FROM t WHERE a > 9; RAISE NOTICE '%', FOUND; \
             INSERT INTO t VALUES (5); RAISE NOTICE '%', FOUND; END",
            vec!["f", "t", "f", "t"],
        ),
        (
            "DECLARE i int; BEGIN FOR i IN 1..0 LOOP END LOOP; RAISE NOTICE '%', FOUND; \
             FOR i IN 1..2 LOOP END LOOP; RAISE NOTICE '%', FOUND; END",
            vec!["f", "t"],
        ),
        (
            "DECLARE x int; BEGIN FOREACH x IN ARRAY '{}'::int[] LOOP END LOOP; \
             RAISE NOTICE '%', FOUND; FOREACH x IN ARRAY ARRAY[1] LOOP END LOOP; \
             RAISE NOTICE '%', FOUND; END",
            vec!["f", "t"],
        ),
        (
            "DECLARE r record; BEGIN PERFORM 1; FOR r IN SELECT * FROM t WHERE false LOOP \
             END LOOP; RAISE NOTICE '%', FOUND; END",
            vec!["f"],
        ),
        (
            "DECLARE r record; BEGIN PERFORM * FROM t WHERE false; FOR r IN SELECT * FROM t LOOP \
             RAISE NOTICE '%', FOUND; EXIT; END LOOP; RAISE NOTICE '%', FOUND; END",
            vec!["f", "t"],
        ),
        (
            "BEGIN PERFORM 1; CREATE TABLE ddl1 (x int); RAISE NOTICE '%', FOUND; END",
            vec!["t"],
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
    child.kill().unwrap();
    child.wait().unwrap();
}
