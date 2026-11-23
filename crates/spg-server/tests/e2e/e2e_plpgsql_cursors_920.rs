//! 9.2.0 — PL/pgSQL cursors: bound cursors with arguments, refcursors,
//! OPEN, FETCH, MOVE, CLOSE and FOR over a cursor, all syntax errors
//! before. Expected values are PostgreSQL 18.6's.

use crate::e2e_canned_audit_round320::tag;
use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, q, unique_dir};

/// The notices of `DO $$ DECLARE … $$`, kept by a function that returns them.
fn run(s: &mut std::net::TcpStream, declare: &str, body: &str) -> String {
    ok(s, "DROP FUNCTION IF EXISTS pf()");
    ok(
        s,
        &format!(
            "CREATE FUNCTION pf() RETURNS text LANGUAGE plpgsql AS $$ \
             DECLARE o text := ''; x int; r record; {declare} BEGIN {body} RETURN o; END $$"
        ),
    );
    one(s, "SELECT pf()")
}

#[test]
fn cursors_move_as_postgresql_moves_them() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE wt (a int, b text)");
    ok(&mut s, "INSERT INTO wt VALUES (1, 'x'), (2, 'y'), (3, 'z')");
    for (declare, body, want) in [
        (
            "c CURSOR FOR SELECT a FROM wt ORDER BY a;",
            "OPEN c; LOOP FETCH c INTO x; EXIT WHEN NOT FOUND; o := o || x; END LOOP; CLOSE c;",
            "123",
        ),
        (
            "c CURSOR (n int, m int) FOR SELECT a FROM wt WHERE a BETWEEN n AND m ORDER BY a;",
            "OPEN c(m := 3, n := 2); FETCH c INTO x; o := o || x || found; CLOSE c; \
             OPEN c(1, m => 2); FETCH LAST FROM c INTO x; o := o || x;",
            "2true2",
        ),
        (
            "c CURSOR FOR SELECT a, b FROM wt ORDER BY a; v wt; n int;",
            "OPEN c; FETCH c INTO r; o := o || r.b; FETCH c INTO v; o := o || v.b; \
             MOVE FORWARD 1 FROM c; GET DIAGNOSTICS n = ROW_COUNT; o := o || found || n; \
             FETCH PRIOR FROM c INTO r; o := o || r.a; MOVE c; MOVE c; o := o || found; \
             FETCH c INTO r; o := o || coalesce(r.b, '-') || found; FETCH FIRST IN c INTO r; \
             o := o || r.a; FETCH ABSOLUTE 2 FROM c INTO r; o := o || r.a; n := -1; \
             FETCH RELATIVE n FROM c INTO r; o := o || r.a; MOVE LAST FROM c; \
             FETCH BACKWARD FROM c INTO r; o := o || r.a; MOVE BACKWARD ALL FROM c; \
             FETCH NEXT FROM c INTO r; o := o || r.a; MOVE FORWARD ALL IN c; CLOSE c;",
            "xytrue12false-false12121",
        ),
        (
            "c CURSOR FOR SELECT a FROM wt ORDER BY a;",
            "FOR y IN c LOOP o := o || y.a; EXIT WHEN y.a = 2; END LOOP; \
             o := o || found || coalesce(c::text, '-');",
            "12true-",
        ),
        (
            "c CURSOR (n int) IS SELECT n + 1 AS q;",
            "<<lp>> FOR y IN c(n := 4) LOOP o := o || y.q; EXIT lp; END LOOP lp;",
            "5",
        ),
        (
            "c refcursor;",
            "OPEN c SCROLL FOR EXECUTE 'SELECT a FROM wt WHERE a > $1 ORDER BY 1' USING 1; \
             FETCH c INTO x; o := o || x; FETCH PRIOR FROM c INTO x; o := o || coalesce(x, 0);",
            "20",
        ),
        // the handler's block takes its cursor along, not the one before it
        (
            "c refcursor; d refcursor := 'kept';",
            "OPEN d FOR SELECT 7; BEGIN OPEN c FOR SELECT 1; RAISE EXCEPTION 'x'; \
             EXCEPTION WHEN OTHERS THEN NULL; END; FETCH d INTO x; o := o || x; \
             BEGIN FETCH c INTO x; EXCEPTION WHEN invalid_cursor_name THEN o := o || 'gone'; END;",
            "7gone",
        ),
        // a write runs when it is first fetched from
        (
            "c refcursor; d refcursor;",
            "OPEN c FOR INSERT INTO wt VALUES (8, 'w') RETURNING a; \
             OPEN d FOR EXECUTE 'INSERT INTO wt VALUES (9) RETURNING a'; FETCH d INTO x; \
             o := o || x || (SELECT count(*) FROM wt); DELETE FROM wt WHERE a > 3;",
            "94",
        ),
        (
            "c CURSOR (n int) FOR SELECT a FROM wt WHERE a = c.n AND a = n;",
            "OPEN c(2.6); FETCH c INTO x; o := o || x;",
            "3",
        ),
        (
            "c CURSOR FOR SELECT 1;",
            "DECLARE c int := 4; BEGIN o := o || c; END; OPEN c; FETCH c INTO x; o := o || x;",
            "41",
        ),
        // a nested block's variable of the name is no cursor
        (
            "c CURSOR FOR SELECT 1;",
            "OPEN c; DECLARE c refcursor; BEGIN OPEN c FOR SELECT 5; FETCH c INTO x; \
             o := o || x; END; FETCH c INTO x; o := o || x;",
            "51",
        ),
    ] {
        assert_eq!(run(&mut s, declare, body), want, "{declare} {body}");
    }
    // a routine's cursors are closed with its statement outside a block
    assert_eq!(one(&mut s, "SELECT count(*) FROM pg_cursors"), "0");
}

#[test]
fn a_function_hands_its_cursor_on() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE wt (a int)",
        "INSERT INTO wt VALUES (1), (2), (3)",
        "CREATE FUNCTION f1(refcursor) RETURNS refcursor LANGUAGE plpgsql AS \
         $$ BEGIN OPEN $1 FOR SELECT a FROM wt ORDER BY a; RETURN $1; END $$",
        "CREATE FUNCTION f2() RETURNS SETOF int LANGUAGE plpgsql AS \
         $$ DECLARE c CURSOR FOR SELECT a FROM wt ORDER BY a; \
         BEGIN FOR y IN c LOOP RETURN NEXT y.a * 2; END LOOP; END $$",
        "CREATE FUNCTION f3(n int) RETURNS int LANGUAGE plpgsql AS \
         $$ DECLARE c CURSOR FOR SELECT sum(a) FROM wt WHERE a <= n; \
         BEGIN FOR y IN c LOOP RETURN y.sum; END LOOP; END $$",
    ] {
        ok(&mut s, sql);
    }
    let child = across_restarts(&dir, child, |s| {
        ok(s, "BEGIN");
        assert_eq!(one(s, "SELECT f1('cc')"), "cc");
        assert_eq!(one(s, "FETCH 2 FROM cc"), "1,2");
        ok(s, "COMMIT");
        assert_eq!(one(s, "SELECT f1('cc')"), "cc");
        assert!(q(s, "FETCH cc").is_err());
        assert_eq!(
            one(s, "SELECT string_agg(f::text, ',') FROM f2() f"),
            "2,4,6"
        );
        assert_eq!(
            one(
                s,
                "SELECT string_agg(a || '-' || f3(a), ',' ORDER BY a) FROM wt"
            ),
            "1-1,2-3,3-6"
        );
        ok(s, "BEGIN");
        one(s, "SELECT string_agg(f::text, ',') FROM f2() f");
        ok(
            s,
            "DO $$ DECLARE c CURSOR FOR SELECT 1; BEGIN FOR y IN c LOOP NULL; END LOOP; END $$",
        );
        assert_eq!(one(s, "SELECT count(*) FROM pg_cursors"), "0");
        assert_eq!(
            tag(
                s,
                "DO $$ DECLARE r refcursor := 'keep'; BEGIN OPEN r FOR SELECT a FROM wt ORDER BY a; END $$"
            ),
            "DO"
        );
        assert_eq!(
            one(s, "SELECT statement FROM pg_cursors").contains("wt"),
            true
        );
        assert_eq!(one(s, "FETCH keep"), "1");
        ok(s, "ROLLBACK");
    });
    let _guard = crate::common::ChildGuard(child);
}

#[test]
fn what_postgresql_refuses() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (body, code, message, position) in [
        (
            "DECLARE r refcursor; x int; BEGIN FETCH r INTO x; END",
            "22004",
            "cursor variable \"r\" is null",
            None,
        ),
        (
            "DECLARE r refcursor := 'zz'; x int; BEGIN FETCH r INTO x; END",
            "34000",
            "cursor \"zz\" does not exist",
            None,
        ),
        (
            "DECLARE r refcursor := 'zz'; BEGIN OPEN r FOR SELECT 1; OPEN r FOR SELECT 1; END",
            "42P03",
            "cursor \"zz\" already in use",
            None,
        ),
        (
            "DECLARE c NO SCROLL CURSOR FOR SELECT 1; x int; BEGIN OPEN c; FETCH PRIOR FROM c INTO x; END",
            "55000",
            "cursor can only scan forward",
            None,
        ),
        (
            "DECLARE c CURSOR (n int) FOR SELECT 1; BEGIN OPEN c; END",
            "42601",
            "cursor \"c\" has arguments",
            Some("58"),
        ),
        (
            "DECLARE c CURSOR FOR SELECT 1; BEGIN OPEN c(1); END",
            "42601",
            "cursor \"c\" has no arguments",
            Some("50"),
        ),
        (
            "DECLARE c CURSOR (n int) FOR SELECT 1; BEGIN OPEN c(q := 3); END",
            "42601",
            "cursor \"c\" has no argument named \"q\"",
            Some("59"),
        ),
        (
            "DECLARE c CURSOR (n int) FOR SELECT 1; BEGIN OPEN c(1, 2); END",
            "42601",
            "too many arguments for cursor \"c\"",
            Some("60"),
        ),
        (
            "DECLARE r refcursor; BEGIN FOR x IN r LOOP NULL; END LOOP; END",
            "42601",
            "cursor FOR loop must use a bound cursor variable",
            Some("43"),
        ),
        (
            "DECLARE x int; BEGIN OPEN x FOR SELECT 1; END",
            "42804",
            "variable \"x\" must be of type cursor or refcursor",
            Some("33"),
        ),
        (
            "BEGIN OPEN nosuch; END",
            "42601",
            "\"nosuch\" is not a known variable",
            Some("18"),
        ),
        (
            "DECLARE r refcursor; x int; BEGIN OPEN r FOR SELECT 1; FETCH ALL FROM r INTO x; END",
            "0A000",
            "FETCH statement cannot return multiple rows",
            Some("62"),
        ),
    ] {
        let e = refused(&mut s, &format!("DO $$ {body} $$"));
        let message_line = e.1.lines().next().unwrap_or_default();
        assert_eq!(
            (e.0.as_str(), message_line, e.2.as_deref()),
            (code, message, position),
            "{body}"
        );
    }
}
