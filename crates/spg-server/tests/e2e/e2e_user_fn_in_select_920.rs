//! 9.2.0 — a user function whose body reads a table runs in a select
//! list, on its own or beside other items. The streaming path the server
//! takes built its evaluation context without the engine, so
//! `SELECT f(a) FROM t` failed with `a body with its own FROM needs the
//! engine`, where the same call in a WHERE clause ran. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_function_reading_a_table_runs_in_a_select_list() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE r2 (a int, b int)");
    ok(&mut s, "INSERT INTO r2 VALUES (1, 1), (1, 2), (2, 3)");
    ok(
        &mut s,
        "CREATE FUNCTION f60(x int) RETURNS bigint LANGUAGE sql AS 'SELECT count(*) FROM r2 WHERE a = x'",
    );
    ok(
        &mut s,
        "CREATE FUNCTION g60(x int) RETURNS int LANGUAGE sql AS 'SELECT x + (SELECT max(b) FROM r2)'",
    );
    ok(
        &mut s,
        "CREATE FUNCTION h60(x int) RETURNS int LANGUAGE plpgsql AS $$ DECLARE n int; \
         BEGIN SELECT count(*) INTO n FROM r2 WHERE b > x; RETURN n; END $$",
    );
    assert_eq!(one(&mut s, "SELECT f60(a) FROM r2 ORDER BY b"), "2,2,1");
    assert_eq!(
        one(
            &mut s,
            "SELECT a + 1 || ':' || f60(a) || ':' || g60(a) || ':' || h60(b) FROM r2 ORDER BY b"
        ),
        "2:2:4:2,2:2:4:1,3:1:5:0"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT f60(a), h60(b) FROM r2 WHERE b > 1 ORDER BY b"
        ),
        "2|1,1|0"
    );
    // the same call with no ORDER BY, and under an ordering an index holds
    assert_eq!(one(&mut s, "SELECT f60(a) FROM r2 WHERE b = 3"), "1");
    ok(&mut s, "CREATE TABLE r3 (a int, b int NOT NULL)");
    ok(&mut s, "CREATE INDEX r3_b ON r3 (b)");
    ok(&mut s, "INSERT INTO r3 VALUES (1, 30), (2, 20), (1, 10)");
    assert_eq!(one(&mut s, "SELECT f60(a) FROM r3 ORDER BY b"), "2,1,2");
    let _ = child.kill();
    let _ = child.wait();
}
