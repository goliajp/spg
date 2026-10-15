//! 9.2.0 — `ts_rewrite`, tsquery operators beside an untyped string, and
//! `ts_debug` in a SELECT list, as PostgreSQL 18.6 answers them.
//!
//! `ts_rewrite` replaced a matching node where it stood and nothing else:
//! the operands of the result came out in the written order where
//! PostgreSQL puts them in its own canonical one, and a target matching
//! some of an AND's (OR's) operands was never found. `tsquery && 'cats'`
//! was read as the inet operator, `tsquery || 'cats'` as text
//! concatenation, and `ts_debug` was unknown outside FROM. Expected values
//! are PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn ts_rewrite_orders_its_result_as_postgres_does() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (args, rewritten) in [
        ("'a & cats'::tsquery, 'a', 'b'", "'cats' & 'b'"),
        ("'cats & a'::tsquery, 'a', 'b'", "'cats' & 'b'"),
        ("'a & y'::tsquery, 'a', 'c'", "'y' & 'c'"),
        ("'y & a'::tsquery, 'a', 'c'", "'y' & 'c'"),
        ("'b & a'::tsquery, 'zz', 'q'", "'b' & 'a'"),
        ("'a & y & x'::tsquery, 'a & y'::tsquery, 'c'", "'c' & 'x'"),
        ("'x | a'::tsquery, 'a', 'z & w'::tsquery", "'z' & 'w' | 'x'"),
        ("'a'::tsquery, 'a', 'z & w'::tsquery", "'z' & 'w'"),
        ("'!a & y'::tsquery, 'a', 'c'", "'y' & !'c'"),
        ("'a <-> y'::tsquery, 'a', 'c'", "'c' <-> 'y'"),
        ("'(a | b) & y'::tsquery, 'a', 'c'", "'y' & ( 'b' | 'c' )"),
        (
            "'w & a & y'::tsquery, 'a', 'b & c'::tsquery",
            "'w' & 'y' & 'b' & 'c'",
        ),
        (
            "'x | (a & y)'::tsquery, 'a'::tsquery, 'z & w'::tsquery",
            "'x' | 'y' & 'z' & 'w'",
        ),
        // more than two operands fold back with the last one second
        (
            "'a & b & c & d & e'::tsquery, 'zz', 'q'",
            "'e' & 'c' & 'b' & 'a' & 'd'",
        ),
        (
            "'a | b | c | d'::tsquery, 'c', 'q'",
            "'q' | 'b' | 'a' | 'd'",
        ),
        ("to_tsquery('a'), to_tsquery('a'), to_tsquery('b & c')", ""),
        // what was substituted is not searched again
        ("'x & a'::tsquery, 'a', 'a & b'::tsquery", "'a' & 'b' & 'x'"),
        (
            "'a & b & x'::tsquery, 'a & b'::tsquery, 'b | a'::tsquery",
            "'x' & ( 'b' | 'a' )",
        ),
    ] {
        let sql = format!("SELECT ts_rewrite({args})");
        assert_eq!(ok(&mut s, &sql), [rewritten], "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_untyped_string_beside_a_tsquery_is_a_tsquery() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, out) in [
        ("SELECT 'a & b'::tsquery && 'cats'", "'a' & 'b' & 'cats'"),
        ("SELECT 'a & b'::tsquery || 'cats'", "'a' & 'b' | 'cats'"),
        ("SELECT 'cats' && 'a & b'::tsquery", "'cats' & 'a' & 'b'"),
        ("SELECT 'cats' || 'a'::tsquery", "'cats' | 'a'"),
        ("SELECT 'a'::tsquery || 'b | c'", "'a' | 'b' | 'c'"),
        // text is not converted: `||` concatenates it
        ("SELECT 'a'::tsquery || 'cats'::text", "'a'cats"),
    ] {
        assert_eq!(ok(&mut s, sql), [out], "{sql}");
    }
    for (sql, other) in [
        ("SELECT 'a'::tsquery && 'cats'::text", "text"),
        ("SELECT 'a'::tsquery && 5", "integer"),
    ] {
        let (msg, _) = err_detail(&mut s, sql);
        assert_eq!(
            msg,
            format!("42883 operator does not exist: tsquery && {other}")
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn ts_debug_in_a_select_list_gives_a_record_per_token() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    assert_eq!(
        ok(&mut s, "SELECT ts_debug('english', 'a b')"),
        [
            "(asciiword,\"Word, all ASCII\",a,{english_stem},english_stem,{})",
            "(blank,\"Space symbols\",\" \",{},,)",
            "(asciiword,\"Word, all ASCII\",b,{english_stem},english_stem,{b})",
        ]
    );
    assert_eq!(
        ok(&mut s, "SELECT ts_debug('Hello, world!')"),
        [
            "(asciiword,\"Word, all ASCII\",Hello,{english_stem},english_stem,{hello})",
            "(blank,\"Space symbols\",\", \",{},,)",
            "(asciiword,\"Word, all ASCII\",world,{english_stem},english_stem,{world})",
            "(blank,\"Space symbols\",!,{},,)",
        ]
    );
    assert_eq!(
        ok(&mut s, "SELECT (ts_debug('simple', 'x-y')).token"),
        ["x-y", "x", "-", "y"]
    );
    assert_eq!(
        ok(&mut s, "SELECT ts_debug('simple', NULL)"),
        Vec::<String>::new()
    );
    assert_eq!(
        ok(&mut s, "SELECT ts_debug('simple', 'ab cd') AS d, 1 AS k"),
        [
            "(asciiword,\"Word, all ASCII\",ab,{simple},simple,{ab})|1",
            "(blank,\"Space symbols\",\" \",{},,)|1",
            "(asciiword,\"Word, all ASCII\",cd,{simple},simple,{cd})|1",
        ]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
