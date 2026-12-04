//! A column `DEFAULT nextval('s')` beside a call to a function whose body
//! draws from `s` too: each call takes a new number. The column's counter
//! numbered on its own while the body drew from the statement's copy, so
//! `(a DEFAULT nextval('s'), b DEFAULT f())` stored (1,1), (2,2), (3,3) and
//! the sequence moved half as far. Expected values are PostgreSQL 18.6's
//! for the same statements.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn run(s: &mut TcpStream, sqls: &[&str]) {
    for sql in sqls {
        ok(s, sql);
    }
}

fn rows(s: &mut TcpStream, table: &str, cols: &str) -> String {
    one(
        s,
        &format!("SELECT string_agg(concat_ws(':', {cols}), ',' ORDER BY y) FROM {table}"),
    )
}

#[test]
fn a_counter_and_a_function_draw_from_one_sequence() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE SEQUENCE s",
            "CREATE FUNCTION f() RETURNS bigint LANGUAGE sql VOLATILE AS $$SELECT nextval('s')$$",
            "CREATE TABLE t (a bigint DEFAULT nextval('s'), b bigint DEFAULT f(), y int)",
            "INSERT INTO t (y) VALUES (1)",
            "INSERT INTO t (y) VALUES (2), (3)",
        ],
    );
    assert_eq!(rows(&mut s, "t", "a, b, y"), "1:2:1,3:4:2,5:6:3");
    assert_eq!(one(&mut s, "SELECT currval('s')"), "6");
    assert_eq!(
        one(&mut s, "SELECT nextval('s'), f(), nextval('s')"),
        "7|8|9"
    );
    assert_eq!(one(&mut s, "SELECT nextval('s'), nextval('s')"), "10|11");
    run(
        &mut s,
        &[
            "CREATE TABLE u (a bigint, b bigint, y int)",
            "INSERT INTO u VALUES (nextval('s'), f(), 1)",
        ],
    );
    assert_eq!(rows(&mut s, "u", "a, b"), "12:13");
    // a PL/pgSQL body, and a body that draws through another function
    run(
        &mut s,
        &[
            "CREATE SEQUENCE s2",
            "CREATE FUNCTION g2() RETURNS bigint LANGUAGE plpgsql VOLATILE AS \
             $$BEGIN RETURN nextval('s2'); END$$",
            "CREATE TABLE t2 (a bigint DEFAULT nextval('s2'), b bigint DEFAULT g2(), y int)",
            "INSERT INTO t2 (y) VALUES (1), (2)",
            "CREATE SEQUENCE s3",
            "CREATE FUNCTION f3() RETURNS bigint LANGUAGE sql VOLATILE AS $$SELECT nextval('s3')$$",
            "CREATE FUNCTION h3() RETURNS bigint LANGUAGE sql VOLATILE AS $$SELECT f3() + 0$$",
            "CREATE TABLE t3 (a bigint DEFAULT nextval('s3'), b bigint DEFAULT h3(), y int)",
            "INSERT INTO t3 (y) VALUES (1), (2)",
        ],
    );
    assert_eq!(rows(&mut s, "t2", "a, b, y"), "1:2:1,3:4:2");
    assert_eq!(rows(&mut s, "t3", "a, b, y"), "1:2:1,3:4:2");
    assert_eq!(one(&mut s, "SELECT currval('s2'), currval('s3')"), "4|4");
    // INSERT … SELECT: the function in a default, then in the source
    run(
        &mut s,
        &[
            "CREATE SEQUENCE s4",
            "CREATE FUNCTION f4() RETURNS bigint LANGUAGE sql VOLATILE AS $$SELECT nextval('s4')$$",
            "CREATE TABLE t4 (a bigint DEFAULT nextval('s4'), b bigint DEFAULT f4(), y int)",
            "INSERT INTO t4 (y) SELECT g FROM generate_series(1, 3) g",
            "INSERT INTO t4 (y) SELECT random()::int * 0 + g FROM generate_series(4, 5) g",
            "CREATE TABLE t5 (a bigint DEFAULT nextval('s4'), b bigint, y int)",
            "INSERT INTO t5 (b, y) SELECT f4(), g FROM generate_series(1, 3) g",
        ],
    );
    assert_eq!(
        rows(&mut s, "t4", "a, b, y"),
        "1:2:1,3:4:2,5:6:3,7:8:4,9:10:5"
    );
    assert_eq!(rows(&mut s, "t5", "a, b, y"), "12:11:1,14:13:2,16:15:3");
    assert_eq!(one(&mut s, "SELECT currval('s4')"), "16");
    // an explicit value, DEFAULT VALUES, DEFAULT written, RETURNING, lastval
    run(
        &mut s,
        &[
            "CREATE SEQUENCE s6",
            "CREATE FUNCTION f6() RETURNS bigint LANGUAGE sql VOLATILE AS $$SELECT nextval('s6')$$",
            "CREATE TABLE t6 (a bigint DEFAULT nextval('s6'), b bigint DEFAULT f6(), y int)",
        ],
    );
    let returned = |s: &mut TcpStream, sql: &str| {
        one(
            s,
            &format!("WITH i AS ({sql} RETURNING a, b) SELECT concat_ws(':', a, b) FROM i"),
        )
    };
    assert_eq!(returned(&mut s, "INSERT INTO t6 (y) VALUES (1)"), "1:2");
    assert_eq!(
        returned(&mut s, "INSERT INTO t6 (a, y) VALUES (100, 2)"),
        "100:3"
    );
    assert_eq!(returned(&mut s, "INSERT INTO t6 (y) VALUES (3)"), "4:5");
    assert_eq!(one(&mut s, "SELECT currval('s6'), lastval()"), "5|5");
    run(
        &mut s,
        &[
            "CREATE TABLE t7 (a bigint DEFAULT nextval('s6') PRIMARY KEY, b bigint DEFAULT f6(), y int)",
            "INSERT INTO t7 DEFAULT VALUES",
            "INSERT INTO t7 VALUES (DEFAULT, DEFAULT, 1), (DEFAULT, DEFAULT, 2)",
        ],
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(a || ':' || b, ',' ORDER BY a) FROM t7"
        ),
        "6:7,8:9,10:11"
    );
    assert_eq!(one(&mut s, "SELECT currval('s6')"), "11");
    // the statement's clock is still read once
    run(
        &mut s,
        &[
            "CREATE TABLE t8 (a bigint DEFAULT nextval('s6'), b bigint DEFAULT f6(), \
             c timestamptz DEFAULT now(), y int)",
            "INSERT INTO t8 (y) SELECT g FROM generate_series(1, 3) g",
        ],
    );
    assert_eq!(rows(&mut s, "t8", "a, b, y"), "12:13:1,14:15:2,16:17:3");
    assert_eq!(one(&mut s, "SELECT count(DISTINCT c) FROM t8"), "1");
    child.kill().unwrap();
    child.wait().unwrap();
}
