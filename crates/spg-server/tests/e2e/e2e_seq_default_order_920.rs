//! `INSERT … SELECT` evaluates a row's defaults right after that row of
//! the source. With `x DEFAULT nextval('s')`, `INSERT INTO t (y) SELECT
//! nextval('s') FROM generate_series(1,3)` stored (4,1), (5,2), (6,3): the
//! whole SELECT ran before the first default. Expected values are
//! PostgreSQL 18.6's for the same statements.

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
fn a_row_draws_its_defaults_before_the_next_source_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE SEQUENCE s",
            "CREATE TABLE t (x int DEFAULT nextval('s'), y int)",
            "INSERT INTO t (y) SELECT nextval('s') FROM generate_series(1,3)",
            "CREATE SEQUENCE s3",
            "CREATE TABLE t3 (a int DEFAULT nextval('s3'), y int, b int DEFAULT nextval('s3'))",
            "INSERT INTO t3 (y) SELECT nextval('s3') FROM generate_series(1,3)",
            "CREATE TABLE ts (id serial, y int)",
            "INSERT INTO ts (y) SELECT nextval('ts_id_seq') FROM generate_series(1,3)",
        ],
    );
    assert_eq!(rows(&mut s, "t", "x, y"), "2:1,4:3,6:5");
    assert_eq!(rows(&mut s, "t3", "a, y, b"), "2:1:3,5:4:6,8:7:9");
    assert_eq!(rows(&mut s, "ts", "id, y"), "2:1,4:3,6:5");
    // a WHERE that draws, a LIMIT, a join, RETURNING, currval
    run(
        &mut s,
        &[
            "CREATE SEQUENCE s6",
            "CREATE TABLE t6 (x int DEFAULT nextval('s6'), y int)",
            "INSERT INTO t6 (y) SELECT g FROM generate_series(1,3) g WHERE nextval('s6') > 0",
            "CREATE SEQUENCE s5",
            "CREATE TABLE t5 (x int DEFAULT nextval('s5'), y int)",
            "INSERT INTO t5 (y) SELECT nextval('s5') FROM generate_series(1,5) LIMIT 3",
            "CREATE TABLE src (g int)",
            "INSERT INTO src VALUES (10), (20), (30)",
            "CREATE SEQUENCE s10",
            "CREATE TABLE t10 (x int DEFAULT nextval('s10'), y int, z int)",
            "INSERT INTO t10 (y, z) SELECT nextval('s10'), a.g FROM src a JOIN src b ON a.g = b.g",
            "CREATE SEQUENCE s21",
            "CREATE TABLE t21 (x int DEFAULT nextval('s21'), y int)",
            "SELECT nextval('s21')",
            "INSERT INTO t21 (y) SELECT currval('s21') FROM generate_series(1,3)",
        ],
    );
    assert_eq!(rows(&mut s, "t6", "x, y"), "2:1,4:2,6:3");
    assert_eq!(rows(&mut s, "t5", "x, y"), "2:1,4:3,6:5");
    assert_eq!(rows(&mut s, "t10", "x, y, z"), "2:1:10,4:3:20,6:5:30");
    assert_eq!(rows(&mut s, "t21", "x, y"), "2:1,3:2,4:3");
    run(
        &mut s,
        &[
            "CREATE SEQUENCE s12",
            "CREATE TABLE t12 (x int DEFAULT nextval('s12'), y int)",
        ],
    );
    assert_eq!(
        one(
            &mut s,
            "WITH i AS (INSERT INTO t12 (y) SELECT nextval('s12') FROM generate_series(1,2) \
             RETURNING x, y) SELECT string_agg(x || ':' || y, ',' ORDER BY y) FROM i"
        ),
        "2:1,4:3"
    );
    assert_eq!(one(&mut s, "SELECT currval('s12'), lastval()"), "4|4");
    // a source that gathers its rows first draws them all first, as on PostgreSQL
    run(
        &mut s,
        &[
            "CREATE SEQUENCE s7",
            "CREATE TABLE t7 (x int DEFAULT nextval('s7'), y int)",
            "INSERT INTO t7 (y) SELECT max(nextval('s7')) FROM generate_series(1,3)",
            "CREATE SEQUENCE s8",
            "CREATE TABLE t8 (x int DEFAULT nextval('s8'), y int)",
            "INSERT INTO t8 (y) SELECT DISTINCT nextval('s8') FROM generate_series(1,3)",
        ],
    );
    assert_eq!(rows(&mut s, "t7", "x, y"), "4:3");
    assert_eq!(rows(&mut s, "t8", "x, y"), "4:1,5:2,6:3");
    // a volatile default that is no sequence: random() after setseed draws
    // as the same select with the default written as its last item does
    run(
        &mut s,
        &[
            "CREATE TABLE tr (a float8 DEFAULT random(), y int, b float8)",
            "SELECT setseed(0.5)",
            "INSERT INTO tr (b, y) SELECT random(), g FROM generate_series(1,3) g",
            "CREATE TABLE tq (a float8, y int, b float8)",
            "SELECT setseed(0.5)",
            "INSERT INTO tq (b, y, a) SELECT random(), g, random() FROM generate_series(1,3) g",
        ],
    );
    assert_eq!(rows(&mut s, "tr", "a, b"), rows(&mut s, "tq", "a, b"));
    // a counter the statement holds no copy of, with a routine that may
    // draw from it, keeps every default of the row after the source,
    // evaluated together in column order as INSERT … VALUES does;
    // PostgreSQL stores (1,2), (3,4), (5,6) in each of these tables
    for (n, cols, setup) in [
        (
            "t9",
            "a, b",
            "CREATE SEQUENCE s{n}; \
             CREATE FUNCTION f{n}() RETURNS bigint LANGUAGE sql VOLATILE AS $$SELECT nextval('s{n}')$$; \
             CREATE TABLE {n} (a bigint DEFAULT nextval('s{n}'), b bigint DEFAULT f{n}(), y int)",
        ),
        (
            "t29",
            "b, a",
            "CREATE SEQUENCE s{n}; \
             CREATE FUNCTION f{n}() RETURNS bigint LANGUAGE sql VOLATILE AS $$SELECT nextval('s{n}')$$; \
             CREATE TABLE {n} (b bigint DEFAULT f{n}(), a bigint DEFAULT nextval('s{n}'), y int)",
        ),
        (
            "t4",
            "id, b",
            "CREATE TABLE {n} (id serial, b bigint, y int); \
             CREATE FUNCTION f{n}() RETURNS bigint LANGUAGE sql VOLATILE AS $$SELECT nextval('{n}_id_seq')$$; \
             ALTER TABLE {n} ALTER COLUMN b SET DEFAULT f{n}()",
        ),
    ] {
        for (t, insert) in [
            (
                n.to_string(),
                "SELECT g FROM generate_series(1,3) g WHERE random() >= 0",
            ),
            (format!("{n}v"), "VALUES (1), (2), (3)"),
        ] {
            for sql in setup.replace("{n}", &t).split("; ") {
                ok(&mut s, sql);
            }
            ok(&mut s, &format!("INSERT INTO {t} (y) {insert}"));
        }
        assert_eq!(
            rows(&mut s, n, cols),
            rows(&mut s, &format!("{n}v"), cols),
            "{n}"
        );
    }
    run(
        &mut s,
        &[
            "CREATE SEQUENCE s15",
            "CREATE TABLE t15 (id serial, a bigint DEFAULT nextval('s15'), y int)",
            "INSERT INTO t15 (y) SELECT nextval('s15') FROM generate_series(1,3)",
        ],
    );
    assert_eq!(rows(&mut s, "t15", "id, a, y"), "1:2:1,2:4:3,3:6:5");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A default that reads the clock, with a source that draws. The clock
/// family is folded to literals before a statement runs, so `now()` moved
/// into the source has to be folded too, and `clock_timestamp()`, read
/// once per row, stays after it: either one moved bare was refused as
/// "function ... does not exist".
#[test]
fn a_clock_default_beside_a_drawing_source() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE TABLE t (id serial PRIMARY KEY, created_at timestamptz DEFAULT now(), \
             r float8 DEFAULT random(), w timestamptz DEFAULT clock_timestamp(), note text)",
            "INSERT INTO t (note) SELECT (random() * 1e9)::bigint::text || ' ' || clock_timestamp()::text",
            "INSERT INTO t (note) SELECT random()::text FROM generate_series(1,3)",
            "CREATE TABLE u (y int, d timestamptz DEFAULT now() + interval '999 milliseconds' * random(), \
             e timestamptz DEFAULT now())",
            "BEGIN",
            "INSERT INTO u (y) SELECT (random() * 0)::int + g FROM generate_series(1,3) g",
        ],
    );
    let in_tx = "SELECT concat_ws(':', count(*), \
                 bool_and(d >= now() AND d < now() + interval '1 second'), bool_and(e = now())) FROM u";
    assert_eq!(one(&mut s, in_tx), "3:t:t");
    run(
        &mut s,
        &[
            "COMMIT",
            "CREATE TABLE v (y int, d timestamptz DEFAULT clock_timestamp() + interval '999 milliseconds' * random())",
            "INSERT INTO v (y) SELECT (random() * 0)::int + g FROM generate_series(1,3) g",
            "CREATE TABLE z (y float8, w timestamptz DEFAULT clock_timestamp())",
            "INSERT INTO z (y) SELECT random() FROM generate_series(1,50)",
        ],
    );
    // read once per row, not once for the statement
    let z = "SELECT count(DISTINCT w) > 1 FROM z";
    assert_eq!(one(&mut s, z), "t");
    let t = "SELECT concat_ws(':', count(*), count(r), bool_and(w >= created_at), \
             bool_and(r >= 0 AND r < 1)) FROM t";
    assert_eq!(one(&mut s, t), "4:4:t:t");
    let v = "SELECT concat_ws(':', count(*), bool_and(d >= now() - interval '1 hour')) FROM v";
    assert_eq!(one(&mut s, v), "3:t");
    child.kill().unwrap();
    child.wait().unwrap();
}
