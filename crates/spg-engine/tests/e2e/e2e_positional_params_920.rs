//! 9.2.0 — `$1`, `$2` in a function body are its arguments by position.
//!
//! A body that named its arguments by position — PostgreSQL's usual
//! spelling for an unnamed argument — failed every call with `parameter $1
//! referenced but only 0 bound by client`, in SQL bodies, in plpgsql ones
//! and in the queries a plpgsql body runs. Expected values are PostgreSQL
//! 18.6's for the same statements.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { rows, .. } = e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    else {
        panic!("{sql}: no rows");
    };
    rows.iter()
        .map(|r| {
            r.values
                .iter()
                .map(|v| spg_engine::eval::value_to_text(v))
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

#[test]
fn a_body_reads_its_arguments_by_position() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (x int)",
        "INSERT INTO t VALUES (1), (2), (3)",
        "CREATE FUNCTION add2(int, int) RETURNS int LANGUAGE sql AS 'SELECT $1 + $2'",
        "CREATE FUNCTION mix(a int, int) RETURNS int LANGUAGE sql AS 'SELECT a * 10 + $2'",
        "CREATE FUNCTION cnt_over(int) RETURNS bigint LANGUAGE sql \
         AS 'SELECT count(*) FROM t WHERE x > $1'",
        "CREATE FUNCTION pl1(int, int) RETURNS int LANGUAGE plpgsql \
         AS $$BEGIN RETURN $1 * $2; END$$",
        "CREATE FUNCTION pl2(int, int) RETURNS int LANGUAGE plpgsql AS $$DECLARE r int; \
         BEGIN IF $1 IS NULL THEN RETURN $2; END IF; r := $1 + $2; RETURN r; END$$",
        "CREATE FUNCTION pl3(int) RETURNS bigint LANGUAGE plpgsql AS $$DECLARE n bigint; \
         d int := $1 * 2; BEGIN SELECT count(*) INTO n FROM t WHERE x > $1; \
         RETURN n * 100 + d; END$$",
        "CREATE FUNCTION sr(int) RETURNS SETOF int LANGUAGE plpgsql \
         AS $$BEGIN RETURN NEXT $1; RETURN NEXT $1 + 1; END$$",
        "CREATE FUNCTION sr2(int) RETURNS SETOF int LANGUAGE plpgsql \
         AS $$BEGIN RETURN QUERY SELECT x FROM t WHERE x > $1 ORDER BY x; END$$",
        "PREPARE p(int) AS SELECT add2($1, 100)",
    ] {
        e.execute(sql)
            .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    }
    for (sql, want) in [
        (
            "SELECT add2(1, 2), mix(4, 5), cnt_over(1), pl1(3, 4), pl2(NULL, 7), pl2(1, 7)",
            vec!["3|45|2|12|7|8"],
        ),
        ("SELECT cnt_over(x) FROM t ORDER BY 1", vec!["0", "1", "2"]),
        ("SELECT add2(x, 1) FROM t ORDER BY 1", vec!["2", "3", "4"]),
        ("SELECT pl3(1)", vec!["202"]),
        ("SELECT * FROM sr(5)", vec!["5", "6"]),
        ("SELECT * FROM sr2(1)", vec!["2", "3"]),
        // the statement's own parameter is not the function's
        ("EXECUTE p(5)", vec!["105"]),
    ] {
        assert_eq!(rows(&mut e, sql), want, "{sql}");
    }
}
