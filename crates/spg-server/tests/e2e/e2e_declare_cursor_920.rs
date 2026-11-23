//! 9.2.0 — DECLARE CURSOR: WITH HOLD outside a transaction block, which
//! was refused; what PostgreSQL 18.6 refuses of one; and `pg_cursors`,
//! which listed nothing.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};
use crate::e2e_utility_wire_shape_v7411::parse_describe_execute;

#[test]
fn a_held_cursor_needs_no_block() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE wt (a int)");
    ok(&mut s, "INSERT INTO wt VALUES (1), (2), (3)");
    let declare = "DECLARE c CURSOR WITH HOLD FOR SELECT a FROM wt ORDER BY a";
    ok(&mut s, declare);
    ok(&mut s, "DELETE FROM wt");
    assert_eq!(one(&mut s, "FETCH c"), "1");
    // a rollback takes nothing of it
    ok(&mut s, "BEGIN");
    ok(&mut s, "ROLLBACK");
    assert_eq!(one(&mut s, "FETCH ALL FROM c"), "2,3");
    assert!(err(&mut s, declare).contains("cursor \"c\" already exists"));
    let e = err(&mut s, "DECLARE d CURSOR FOR SELECT 1");
    assert!(e.contains("DECLARE CURSOR can only be used in transaction blocks"));
    // declared over the extended protocol
    assert_eq!(
        parse_describe_execute(&mut s, "DECLARE x NO SCROLL CURSOR WITH HOLD FOR SELECT 1").error,
        None
    );
    ok(&mut s, "BEGIN");
    ok(&mut s, "DECLARE b BINARY CURSOR FOR TABLE wt");
    ok(&mut s, "DECLARE u CURSOR FOR SELECT a FROM wt FOR UPDATE");
    let listed = "SELECT string_agg(concat_ws(' ', name, statement, is_holdable, is_binary, \
                  is_scrollable, creation_time > now() - interval '1 hour'), '; ' ORDER BY name) \
                  FROM pg_cursors";
    assert_eq!(
        one(&mut s, listed),
        "b DECLARE b BINARY CURSOR FOR TABLE wt f t t t; \
         c DECLARE c CURSOR WITH HOLD FOR SELECT a FROM wt ORDER BY a t f t t; \
         u DECLARE u CURSOR FOR SELECT a FROM wt FOR UPDATE f f f t; \
         x DECLARE x NO SCROLL CURSOR WITH HOLD FOR SELECT 1 t f f t"
    );
    err(&mut s, "FETCH PRIOR FROM u");
    ok(&mut s, "ROLLBACK");
    ok(&mut s, "CLOSE c");
    assert_eq!(
        one(&mut s, "SELECT string_agg(name, ',') FROM pg_cursors"),
        "x"
    );
}

#[test]
fn what_a_declaration_may_not_be() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE wt (a int)");
    for (rest, code, message, position) in [
        (
            "INSENSITIVE CURSOR FOR SELECT a FROM wt FOR UPDATE",
            "42P11",
            "DECLARE INSENSITIVE CURSOR ... FOR UPDATE is not valid",
            None,
        ),
        (
            "SCROLL CURSOR FOR SELECT a FROM wt FOR SHARE",
            "0A000",
            "DECLARE SCROLL CURSOR ... FOR SHARE is not supported",
            None,
        ),
        (
            "CURSOR WITH HOLD FOR SELECT a FROM wt FOR KEY SHARE",
            "0A000",
            "DECLARE CURSOR WITH HOLD ... FOR KEY SHARE is not supported",
            None,
        ),
        (
            "ASENSITIVE INSENSITIVE CURSOR FOR SELECT 1",
            "42P11",
            "cannot specify both ASENSITIVE and INSENSITIVE",
            None,
        ),
        (
            "NO SCROLL SCROLL CURSOR FOR SELECT 1",
            "42P11",
            "cannot specify both SCROLL and NO SCROLL",
            None,
        ),
        (
            "CURSOR FOR WITH x AS (INSERT INTO wt VALUES (1) RETURNING a) SELECT * FROM x",
            "0A000",
            "DECLARE CURSOR must not contain data-modifying statements in WITH",
            None,
        ),
        (
            "CURSOR FOR INSERT INTO wt VALUES (1) RETURNING a",
            "42601",
            "syntax error at or near \"INSERT\"",
            Some("22"),
        ),
        (
            "CURSOR FOR SELECT 1 INTO foo",
            "42601",
            "SELECT ... INTO is not allowed here",
            Some("36"),
        ),
    ] {
        ok(&mut s, "BEGIN");
        let e = refused(&mut s, &format!("DECLARE c {rest}"));
        assert_eq!(
            (e.0.as_str(), e.1.as_str(), e.2.as_deref()),
            (code, message, position),
            "{rest}"
        );
        ok(&mut s, "ROLLBACK");
    }
}
