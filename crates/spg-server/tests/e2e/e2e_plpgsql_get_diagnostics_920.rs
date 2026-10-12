//! 9.2.0 — PL/pgSQL's GET DIAGNOSTICS, as PostgreSQL 18.6 answers it:
//! ROW_COUNT is the rows the last SQL statement processed (an assignment,
//! IF or FOR leaves it), PG_CONTEXT names where the body is, and GET
//! STACKED DIAGNOSTICS in a handler reads the caught error's SQLSTATE,
//! message, DETAIL and HINT. STACKED outside a handler is 0Z002, a
//! STACKED item in GET CURRENT is 42601, and an undeclared target is
//! refused. SPG answered a syntax error.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn get_diagnostics_reads_the_last_statement() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int PRIMARY KEY, b text)",
        "CREATE FUNCTION fd() RETURNS bigint LANGUAGE plpgsql AS $$ DECLARE n bigint; \
         BEGIN UPDATE t SET b = b; GET DIAGNOSTICS n = ROW_COUNT; RETURN n; END $$",
    ] {
        ok(&mut s, sql);
    }
    let n = "GET DIAGNOSTICS n = ROW_COUNT; RAISE NOTICE '%', n;";
    for (body, want) in [
        ("INSERT INTO t VALUES (1,'x'),(2,'y'),(3,'z');", "3"),
        ("UPDATE t SET b = b || '!' WHERE a > 1;", "2"),
        ("DELETE FROM t WHERE a = 99;", "0"),
        ("SELECT a INTO v FROM t;", "1"),
        ("SELECT a INTO v FROM t WHERE a > 9;", "0"),
        ("PERFORM * FROM t;", "3"),
        ("EXECUTE 'UPDATE t SET b = b';", "3"),
        ("", "0"),
        (
            "UPDATE t SET b = b; v := 5; IF true THEN NULL; END IF;",
            "3",
        ),
        ("UPDATE t SET b = b; FOR v IN 1..2 LOOP END LOOP;", "3"),
    ] {
        let sql = format!("DO $$ DECLARE n bigint; v int; BEGIN {body} {n} END $$");
        let msgs = query(&mut s, &sql);
        assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
        let notes: Vec<String> = msgs
            .iter()
            .filter(|m| m.ty == b'N')
            .filter_map(|m| field(&m.body, b'M'))
            .collect();
        assert_eq!(notes, [want], "{sql}");
    }
    assert_eq!(one(&mut s, "SELECT fd()"), "3");
    for (sql, want) in [
        (
            "DO $$ DECLARE n int; c text; BEGIN UPDATE t SET b = b; \
             GET CURRENT DIAGNOSTICS n := ROW_COUNT, c = PG_CONTEXT; RAISE NOTICE '% [%]', n, c; END $$",
            "3 [PL/pgSQL function inline_code_block line 1 at GET DIAGNOSTICS]",
        ),
        (
            "DO $$ DECLARE s text; m text; d text; h text; BEGIN \
             RAISE EXCEPTION 'boom' USING DETAIL = 'it broke', HINT = 'try again', ERRCODE = '22023'; \
             EXCEPTION WHEN others THEN GET STACKED DIAGNOSTICS s = RETURNED_SQLSTATE, \
             m = MESSAGE_TEXT, d = PG_EXCEPTION_DETAIL, h = PG_EXCEPTION_HINT; \
             RAISE NOTICE '%|%|%|%|%', s, m, d, h, SQLERRM; END $$",
            "22023|boom|it broke|try again|boom",
        ),
        (
            "DO $$ DECLARE s text; m text; BEGIN INSERT INTO t VALUES (1,'q'); \
             EXCEPTION WHEN unique_violation THEN GET STACKED DIAGNOSTICS s = RETURNED_SQLSTATE, \
             m = MESSAGE_TEXT; RAISE NOTICE '%|%', s, m; END $$",
            "23505|duplicate key value violates unique constraint \"t_pkey\"",
        ),
    ] {
        let msgs = query(&mut s, sql);
        assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
        // SQLERRM is the primary message: no DETAIL rides on the notice
        let notes: Vec<(Option<String>, Option<String>)> = msgs
            .iter()
            .filter(|m| m.ty == b'N')
            .map(|m| (field(&m.body, b'M'), field(&m.body, b'D')))
            .collect();
        assert_eq!(notes, [(Some(want.to_string()), None)], "{sql}");
    }
    for (sql, code, msg, at) in [
        (
            "DO $$ DECLARE s text; BEGIN GET STACKED DIAGNOSTICS s = RETURNED_SQLSTATE; END $$",
            "0Z002",
            "GET STACKED DIAGNOSTICS cannot be used outside an exception handler",
            None,
        ),
        (
            "DO $$ DECLARE s text; BEGIN BEGIN PERFORM 1/0; EXCEPTION WHEN others THEN NULL; END; \
             GET STACKED DIAGNOSTICS s = RETURNED_SQLSTATE; END $$",
            "0Z002",
            "GET STACKED DIAGNOSTICS cannot be used outside an exception handler",
            None,
        ),
        (
            "DO $$ DECLARE s text; BEGIN GET DIAGNOSTICS s = RETURNED_SQLSTATE; END $$",
            "42601",
            "diagnostics item RETURNED_SQLSTATE is not allowed in GET CURRENT DIAGNOSTICS",
            Some("GET"),
        ),
        (
            "DO $$ BEGIN GET DIAGNOSTICS zz = ROW_COUNT; END $$",
            "42601",
            "\"zz\" is not a known variable",
            Some("zz"),
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        if let Some(at) = at {
            let want = sql.find(at).unwrap() + 1;
            assert_eq!(field(&e.body, b'P'), Some(want.to_string()), "{sql}");
        }
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
