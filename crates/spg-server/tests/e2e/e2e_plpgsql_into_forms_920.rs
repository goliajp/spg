//! 9.2.0 — the INTO forms of PL/pgSQL that SPG refused as syntax errors:
//! `SELECT … INTO STRICT`, `INSERT / UPDATE / DELETE … RETURNING … INTO
//! [STRICT]`, and `EXECUTE … INTO [STRICT] … USING …`. STRICT wants one
//! row (P0002 for none, P0003 for more), a DML statement refuses more than
//! one row even without it, several targets take the columns in turn,
//! USING binds `$n` as of each value's type, and EXECUTE leaves FOUND as it
//! was. A function whose body runs EXECUTE is called from a SELECT too,
//! which SPG refused as a function that writes. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

const MANY: &str = "P0003: query returned more than one row";
const NONE: &str = "P0002: query returned no rows";

#[test]
fn each_into_form_binds_as_pg_does() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b text)",
        "INSERT INTO t VALUES (1, 'x'), (2, 'y')",
        "CREATE FUNCTION e1() RETURNS int LANGUAGE plpgsql AS $$\n\
         DECLARE v int; BEGIN EXECUTE 'SELECT max(a) FROM t' INTO v; RETURN v; END $$",
        "CREATE FUNCTION e2(k int) RETURNS text LANGUAGE plpgsql AS $$\n\
         DECLARE r text; BEGIN EXECUTE 'SELECT b FROM t WHERE a = $1' INTO r USING k; \
         RETURN r; END $$",
        "CREATE FUNCTION e3() RETURNS text LANGUAGE plpgsql AS $$\n\
         DECLARE r record; BEGIN EXECUTE 'SELECT * FROM t ORDER BY a' INTO r; \
         RETURN r.a || r.b; END $$",
        "CREATE FUNCTION e4() RETURNS int LANGUAGE plpgsql AS $$\n\
         DECLARE v int; BEGIN EXECUTE 'SELECT a FROM t' INTO STRICT v; RETURN v; END $$",
        "CREATE FUNCTION e5() RETURNS int LANGUAGE plpgsql AS $$\n\
         DECLARE v int; BEGIN EXECUTE 'SELECT a FROM t WHERE a > 9' INTO STRICT v; \
         RETURN v; END $$",
        "CREATE FUNCTION h1() RETURNS int LANGUAGE plpgsql AS $$\n\
         BEGIN EXECUTE 'SELECT 1'; RETURN 7; END $$",
        "CREATE FUNCTION ins() RETURNS int LANGUAGE plpgsql AS $$ DECLARE v int; \
         BEGIN INSERT INTO t VALUES (8, 'w') RETURNING a INTO v; RETURN v; END $$",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        rows(&mut s, "SELECT e1(), e2(2), e2(5), e3(), h1(), ins()"),
        "2|y||1x|7|8\n"
    );
    ok(&mut s, "DELETE FROM t WHERE a = 8");
    for (sql, error, context) in [
        (
            "SELECT e4()",
            MANY,
            "PL/pgSQL function e4() line 2 at EXECUTE",
        ),
        (
            "SELECT e5()",
            NONE,
            "PL/pgSQL function e5() line 2 at EXECUTE",
        ),
    ] {
        let r = run(&mut s, sql, "");
        assert_eq!(r.error.as_deref(), Some(error), "{sql}");
        assert_eq!(r.context.as_deref(), Some(context), "{sql}");
    }
    // a SELECT's or a DML statement's refusal of rows says what to do;
    // EXECUTE's does not. A `$n` USING does not give is a parse error.
    let hint = "Make sure the query returns a single row, or use LIMIT 1.";
    for (sql, h, p, q) in [
        ("SELECT e4()", None, None, None),
        (
            "DO $$ DECLARE v int; BEGIN SELECT a INTO STRICT v FROM t; END $$",
            Some(hint),
            None,
            None,
        ),
        (
            "DO $$ DECLARE v int; BEGIN INSERT INTO t VALUES (5, 'k'), (6, 'l') \
             RETURNING a INTO v; END $$",
            Some(hint),
            None,
            None,
        ),
        (
            "DO $$ DECLARE v int; BEGIN EXECUTE 'SELECT $1 + $2' INTO v USING 1; END $$",
            None,
            Some("13"),
            Some("SELECT $1 + $2"),
        ),
        // the INTO is blanked out of the query PG parses
        (
            "DO $$ DECLARE v int; BEGIN INSERT INTO t VALUES ('x') RETURNING a INTO v; END $$",
            None,
            Some("23"),
            Some("INSERT INTO t VALUES ('x') RETURNING a"),
        ),
        (
            "DO $$ DECLARE v int; BEGIN SELECT nosuch INTO STRICT v FROM t; END $$",
            None,
            Some("8"),
            Some("SELECT nosuch               FROM t"),
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'H').as_deref(), h, "{sql}");
        assert_eq!(field(&e.body, b'p').as_deref(), p, "{sql}");
        assert_eq!(field(&e.body, b'q').as_deref(), q, "{sql}");
    }
    let block = |line: u32, kind: &str| {
        format!("PL/pgSQL function inline_code_block line {line} at {kind}")
    };
    // what each block says, or the error it fails with and its CONTEXT
    for (body, said) in [
        (
            "SELECT a INTO STRICT v FROM t",
            Err((MANY, block(1, "SQL statement"))),
        ),
        (
            "SELECT a INTO STRICT v FROM t WHERE a > 5",
            Err((NONE, block(1, "SQL statement"))),
        ),
        (
            "SELECT a INTO STRICT v FROM t WHERE a = 1; RAISE NOTICE '%', v",
            Ok("1"),
        ),
        (
            "UPDATE t SET b = b WHERE a > 0 RETURNING a INTO v",
            Err((MANY, block(1, "SQL statement"))),
        ),
        (
            "UPDATE t SET b = b WHERE a > 9 RETURNING a INTO STRICT v",
            Err((NONE, block(1, "SQL statement"))),
        ),
        (
            "UPDATE t SET b = b WHERE a > 9 RETURNING a INTO v; RAISE NOTICE '% %', v, FOUND",
            Ok("<NULL> f"),
        ),
        (
            "UPDATE t SET b = b WHERE a = 1 RETURNING a INTO v; \
             GET DIAGNOSTICS n = ROW_COUNT; RAISE NOTICE '% % %', v, FOUND, n",
            Ok("1 t 1"),
        ),
        (
            "PERFORM 1; EXECUTE 'SELECT a FROM t WHERE a > 100' INTO v; \
             RAISE NOTICE '% %', FOUND, v",
            Ok("t <NULL>"),
        ),
        (
            "EXECUTE 'SELECT a FROM t ORDER BY a' INTO v; GET DIAGNOSTICS n = ROW_COUNT; \
             RAISE NOTICE '% %', v, n",
            Ok("1 2"),
        ),
        (
            "EXECUTE 'SELECT a FROM t WHERE a < 0' INTO v; GET DIAGNOSTICS n = ROW_COUNT; \
             RAISE NOTICE '% % %', v, n, FOUND",
            Ok("<NULL> 0 f"),
        ),
        (
            "SELECT a, b INTO v, w FROM t WHERE a = 2; RAISE NOTICE '% %', v, w",
            Ok("2 y"),
        ),
        (
            "SELECT a INTO v, w FROM t WHERE a = 2; RAISE NOTICE '% %', v, w",
            Ok("2 <NULL>"),
        ),
        (
            "SELECT a, b INTO v FROM t WHERE a = 2; RAISE NOTICE '%', v",
            Ok("2"),
        ),
        (
            "EXECUTE 'SELECT 1' INTO v, n; RAISE NOTICE '% %', v, n",
            Ok("1 <NULL>"),
        ),
        (
            "EXECUTE 'SELECT a FROM t ORDER BY a' USING 1 INTO v; RAISE NOTICE '%', v",
            Ok("1"),
        ),
        (
            "EXECUTE 'SELECT $1' INTO w USING 1::int; RAISE NOTICE '% %', w, pg_typeof(w)",
            Ok("1 text"),
        ),
        (
            "EXECUTE 'SELECT pg_typeof($1)::text || pg_typeof($2)::text || pg_typeof($3)::text' \
             INTO w USING 1.5, 'a', NULL; RAISE NOTICE '%', w",
            Ok("numerictexttext"),
        ),
        (
            "EXECUTE 'SELECT $1::int * 2' INTO v USING '21'; RAISE NOTICE '%', v",
            Ok("42"),
        ),
    ] {
        let sql = format!("DO $$ DECLARE v int; w text; n int; BEGIN {body}; END $$");
        let r = run(&mut s, &sql, "");
        match said {
            Ok(notice) => {
                assert_eq!(r.error, None, "{body}");
                assert_eq!(r.notices, [notice], "{body}");
            }
            Err((error, context)) => {
                assert_eq!(r.error.as_deref(), Some(error), "{body}");
                assert_eq!(r.context.as_deref(), Some(context.as_str()), "{body}");
            }
        }
    }
    // the writes, and what RETURNING … INTO reads of them
    for (body, notice) in [
        (
            "INSERT INTO t VALUES (7, 'q') RETURNING a INTO v; RAISE NOTICE '%', v",
            "7",
        ),
        (
            "UPDATE t SET b = 'r' WHERE a = 7 RETURNING a, b INTO v, w; \
             RAISE NOTICE '% %', v, w",
            "7 r",
        ),
        (
            "DELETE FROM t WHERE a = 7 RETURNING a INTO STRICT v; RAISE NOTICE '%', v",
            "7",
        ),
        (
            "EXECUTE 'INSERT INTO t VALUES ($1, $2)' USING 3, 'z'; \
             EXECUTE 'UPDATE t SET b = b || $1 WHERE a < $2' USING '!', 3; \
             GET DIAGNOSTICS n = ROW_COUNT; RAISE NOTICE '%', n",
            "2",
        ),
        (
            "EXECUTE 'DELETE FROM t WHERE a = 3 RETURNING a' INTO v; RAISE NOTICE '%', v",
            "3",
        ),
    ] {
        let sql = format!("DO $$ DECLARE v int; w text; n int; BEGIN {body}; END $$");
        let r = run(&mut s, &sql, "");
        assert_eq!(r.error, None, "{body}");
        assert_eq!(r.notices, [notice], "{body}");
    }
    assert_eq!(
        rows(&mut s, "SELECT a, b FROM t ORDER BY a"),
        "1|x!\n2|y!\n"
    );
    for sql in [
        "DO $$ DECLARE v int; BEGIN INSERT INTO t VALUES (1) RETURNING a INTO zz; END $$",
        "DO $$ DECLARE v int; BEGIN EXECUTE 'SELECT 1' INTO zz; END $$",
    ] {
        let r = run(&mut s, sql, "");
        let unknown = "42601: \"zz\" is not a known variable";
        assert_eq!(r.error.as_deref(), Some(unknown), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
