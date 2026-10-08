//! 9.2.0 — `CREATE PROCEDURE`, `CALL` and `DROP PROCEDURE`.
//!
//! A PostgreSQL `CREATE PROCEDURE` was taken for a MySQL routine and
//! dropped whole, answering `CREATE`; `CALL` lost its arguments and
//! always said the procedure did not exist; `CREATE OR REPLACE PROCEDURE`
//! was a syntax error and `DROP PROCEDURE` did nothing. Expected values
//! are PostgreSQL 18.6's for the same statements; the procedures are
//! called again after a kill, and after a checkpoint and a kill.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn tag(s: &mut TcpStream, sql: &str) -> String {
    let msgs = query(s, sql);
    let c = msgs.iter().find(|m| m.ty == b'C').expect(sql);
    String::from_utf8_lossy(&c.body[..c.body.len() - 1]).into_owned()
}

fn refusal(s: &mut TcpStream, sql: &str, code: char) -> String {
    let msgs = query(s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    field(&e.body, code as u8).unwrap_or_default()
}

#[test]
fn procedures_are_made_called_and_dropped() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE pt (a int, b text)");
    for (sql, want) in [
        (
            "CREATE PROCEDURE p_ins(x int, y text) LANGUAGE sql AS $$ INSERT INTO pt VALUES \
             (x, y); INSERT INTO pt VALUES ($1 + 1, $2 || '!') $$",
            "CREATE PROCEDURE",
        ),
        (
            "CREATE PROCEDURE p_pl(n int) LANGUAGE plpgsql AS $$ BEGIN FOR i IN 1..n LOOP \
             INSERT INTO pt VALUES (100 + i, 'loop'); END LOOP; END $$",
            "CREATE PROCEDURE",
        ),
        ("CALL p_ins(1, 'a')", "CALL"),
        ("CALL p_pl(2)", "CALL"),
        ("CALL p_ins(y => 'n', x => 7)", "CALL"),
        ("CALL p_ins('5', 'q')", "CALL"),
        (
            "CREATE FUNCTION f1(i int) RETURNS int LANGUAGE sql AS $$ SELECT i $$",
            "CREATE FUNCTION",
        ),
    ] {
        assert_eq!(tag(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        ok(&mut s, "SELECT a || ':' || b FROM pt ORDER BY a"),
        [
            "1:a", "2:a!", "5:q", "6:q!", "7:n", "8:n!", "101:loop", "102:loop"
        ]
    );
    assert_eq!(
        tag(
            &mut s,
            "CREATE OR REPLACE PROCEDURE p_pl(n int) LANGUAGE plpgsql AS $$ BEGIN \
             DELETE FROM pt WHERE a > n; END $$"
        ),
        "CREATE PROCEDURE"
    );
    ok(&mut s, "CALL p_pl(50)");
    assert_eq!(one(&mut s, "SELECT count(*) FROM pt"), "6");
    for (sql, want) in [
        ("SELECT p_pl(1)", "42809 p_pl(integer) is a procedure"),
        ("SELECT p_pl('1')", "42809 p_pl(unknown) is a procedure"),
        (
            "CALL nope(1)",
            "42883 procedure nope(integer) does not exist",
        ),
        ("CALL f1(1)", "42809 f1(integer) is not a procedure"),
        (
            "CALL p_ins(1)",
            "42883 procedure p_ins(integer) does not exist",
        ),
        (
            "DROP FUNCTION p_pl(int)",
            "42809 p_pl(integer) is not a function",
        ),
        (
            "DROP PROCEDURE f1(int)",
            "42809 f1(integer) is not a procedure",
        ),
        (
            "DROP PROCEDURE nope(int)",
            "42883 procedure nope(integer) does not exist",
        ),
        (
            "DROP FUNCTION p_pl",
            "42883 could not find a function named \"p_pl\"",
        ),
        (
            "DROP PROCEDURE f1",
            "42883 could not find a procedure named \"f1\"",
        ),
        (
            "CREATE PROCEDURE p_ins(x int, y text) LANGUAGE sql AS $$ SELECT 1 $$",
            "42723 function \"p_ins\" already exists with same argument types",
        ),
        (
            "CREATE OR REPLACE PROCEDURE f1(i int) LANGUAGE sql AS $$ SELECT 1 $$",
            "42809 cannot change routine kind",
        ),
        (
            "CREATE OR REPLACE FUNCTION p_pl(n int) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
            "42809 cannot change routine kind",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    for (sql, hint) in [
        ("SELECT p_pl(1)", "To call a procedure, use CALL."),
        ("CALL f1(1)", "To call a function, use SELECT."),
        (
            "CALL nope(1)",
            "No procedure matches the given name and argument types. You might need to add \
             explicit type casts.",
        ),
    ] {
        assert_eq!(refusal(&mut s, sql, 'H'), hint, "{sql}");
    }
    assert_eq!(
        refusal(
            &mut s,
            "CREATE OR REPLACE PROCEDURE f1(i int) LANGUAGE sql AS $$ SELECT 1 $$",
            'D'
        ),
        "\"f1\" is a function."
    );
    // overloads are told apart by their argument types
    for sql in [
        "CREATE TABLE ot (v text)",
        "CREATE PROCEDURE ov(x int) LANGUAGE sql AS $$ INSERT INTO ot VALUES ('int ' || x) $$",
        "CREATE PROCEDURE ov(x text) LANGUAGE sql AS $$ INSERT INTO ot VALUES ('text ' || x) $$",
        "CALL ov(1)",
        "CALL ov('a')",
        "CALL ov(2::int)",
        // arguments arrive as the declared types
        "CREATE PROCEDURE pty(x int, y text) LANGUAGE sql AS $$ INSERT INTO ot VALUES \
         (pg_typeof(x)::text || ' ' || pg_typeof(y)::text || ' ' || (x + 1)) $$",
        "CALL pty('7', 'a')",
        "CREATE PROCEDURE pti(x int) LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO ot VALUES (pg_typeof(x)::text || ' ' || (x + 1)); END $$",
        "CALL pti('7')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(v, ',' ORDER BY v COLLATE \"C\") FROM ot"
        ),
        "int 1,int 2,integer 8,integer text 8,text a"
    );
    // an error in a body leaves nothing of it behind, and says where it was
    ok(&mut s, "CREATE TABLE pk (k int PRIMARY KEY)");
    ok(
        &mut s,
        "CREATE PROCEDURE p_half() LANGUAGE sql AS $$ INSERT INTO pk VALUES (1); \
         INSERT INTO pk VALUES (1) $$",
    );
    assert_eq!(
        refusal(&mut s, "CALL p_half()", 'W'),
        "SQL function \"p_half\" statement 2"
    );
    assert_eq!(one(&mut s, "SELECT count(*) FROM pk"), "0");
    ok(
        &mut s,
        "CREATE PROCEDURE p_err() LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'boom'; END $$",
    );
    assert_eq!(err(&mut s, "CALL p_err()"), "P0001 boom");
    assert_eq!(
        refusal(&mut s, "CALL p_err()", 'W'),
        "PL/pgSQL function p_err() line 1 at RAISE"
    );
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            ok(
                s,
                "SELECT proname || ':' || prokind::text || ':' || prorettype::regtype \
                 FROM pg_proc WHERE proname IN ('p_ins', 'f1') ORDER BY 1"
            ),
            ["f1:f:integer", "p_ins:p:void"]
        );
        assert_eq!(
            one(s, "SELECT pg_get_functiondef('p_ins'::regproc)"),
            "CREATE OR REPLACE PROCEDURE public.p_ins(IN x integer, IN y text)\n LANGUAGE sql\n\
             AS $procedure$ INSERT INTO pt VALUES (x, y); INSERT INTO pt VALUES ($1 + 1, \
             $2 || '!') $procedure$\n"
        );
        ok(s, "CALL p_ins(20, 'r')");
        assert_eq!(
            one(
                s,
                "SELECT string_agg(b, ',' ORDER BY a) FROM pt WHERE a >= 20"
            ),
            "r,r!"
        );
        ok(s, "DELETE FROM pt WHERE a >= 20");
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    assert_eq!(
        tag(&mut s, "DROP PROCEDURE p_ins(int, text)"),
        "DROP PROCEDURE"
    );
    assert_eq!(
        err(&mut s, "CALL p_ins(1, 'a')"),
        "42883 procedure p_ins(integer, unknown) does not exist"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
