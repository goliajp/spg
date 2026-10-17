//! 9.2.0 — a SELECT reads no row past OFFSET + LIMIT, and runs its WHERE and
//! its target list row by row, as PostgreSQL 18.6 does: a volatile call
//! (`nextval`) ran for every row of a materialised source, a derived table
//! or every arm of a UNION ALL, and a UNION ALL lost rows to its OFFSET.
//! Every expected value is what PostgreSQL 18.6 answers.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { rows, .. } =
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"))
    else {
        panic!("no rows for {sql}");
    };
    let row = |r: &spg_storage::Row| {
        let cells: Vec<String> = r
            .values
            .iter()
            .map(spg_engine::eval::value_to_text)
            .collect();
        cells.join("|")
    };
    rows.iter().map(row).collect()
}

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE tc (i int)",
        "INSERT INTO tc SELECT generate_series(1,5)",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

#[test]
fn no_row_past_offset_and_limit_is_read() {
    // (statement over sequence s, its rows, then what nextval('s') answers)
    let cases: &[(&str, &[&str], &str)] = &[
        (
            "SELECT nextval('s') FROM generate_series(1,5) LIMIT 2",
            &["1", "2"],
            "3",
        ),
        (
            "SELECT nextval('s') FROM (VALUES (1),(2),(3),(4),(5)) v(x) LIMIT 2",
            &["1", "2"],
            "3",
        ),
        (
            "SELECT nextval('s') FROM unnest(ARRAY[1,2,3,4,5]) LIMIT 2",
            &["1", "2"],
            "3",
        ),
        (
            "SELECT nextval('s') FROM generate_series(1,5) OFFSET 3",
            &["4", "5"],
            "6",
        ),
        (
            "SELECT nextval('s') FROM generate_series(1,5) LIMIT 2 OFFSET 1",
            &["2", "3"],
            "4",
        ),
        (
            "SELECT g FROM generate_series(1,5) g WHERE nextval('s') > 0 LIMIT 2",
            &["1", "2"],
            "3",
        ),
        (
            "SELECT x FROM (VALUES (1),(2),(3),(4),(5)) v(x) WHERE nextval('s') > 0 LIMIT 2",
            &["1", "2"],
            "3",
        ),
        (
            "SELECT i FROM tc WHERE nextval('s') > 0 LIMIT 2",
            &["1", "2"],
            "3",
        ),
        ("SELECT nextval('s') FROM tc LIMIT 0 OFFSET 2", &[], "1"),
        (
            "SELECT i FROM tc WHERE nextval('s') > 0 LIMIT 0 OFFSET 2",
            &[],
            "1",
        ),
        (
            "SELECT i, nextval('s') FROM tc LIMIT 2 OFFSET 1",
            &["2|2", "3|3"],
            "4",
        ),
        (
            "SELECT i FROM tc WHERE nextval('s') % 2 = 0 LIMIT 1 OFFSET 1",
            &["4"],
            "5",
        ),
        (
            "SELECT * FROM (SELECT nextval('s') FROM generate_series(1,5)) q LIMIT 2",
            &["1", "2"],
            "3",
        ),
        (
            "SELECT * FROM (SELECT nextval('s') FROM generate_series(1,5)) q LIMIT 2 OFFSET 1",
            &["2", "3"],
            "4",
        ),
        (
            "SELECT * FROM (SELECT nextval('s') FROM generate_series(1,5) LIMIT 4) q LIMIT 2",
            &["1", "2"],
            "3",
        ),
        (
            "SELECT nextval('s') FROM generate_series(1,2) UNION ALL SELECT nextval('s') + 100 LIMIT 2",
            &["1", "2"],
            "3",
        ),
        (
            "SELECT nextval('s') FROM generate_series(1,2) UNION ALL \
             SELECT nextval('s') FROM generate_series(1,3) LIMIT 3",
            &["1", "2", "3"],
            "4",
        ),
        (
            "SELECT nextval('s') FROM generate_series(1,3) UNION ALL SELECT nextval('s') OFFSET 2",
            &["3", "4"],
            "5",
        ),
        (
            "SELECT nextval('s') FROM generate_series(1,5) LIMIT 0 OFFSET 2",
            &[],
            "1",
        ),
        (
            "SELECT nextval('s') FROM generate_series(1,3) UNION ALL SELECT 9 LIMIT 0 OFFSET 2",
            &[],
            "1",
        ),
        ("SELECT nextval('s') LIMIT 0", &[], "1"),
        ("SELECT nextval('s') OFFSET 1", &[], "2"),
        (
            "SELECT x FROM (VALUES (1),(2)) v(x) WHERE nextval('s') > 0 LIMIT 0 OFFSET 1",
            &[],
            "1",
        ),
    ];
    for &(sql, want, next) in cases {
        let mut e = engine();
        e.execute("CREATE SEQUENCE s").unwrap();
        assert_eq!(rows(&mut e, sql), want, "{sql}");
        assert_eq!(rows(&mut e, "SELECT nextval('s')"), [next], "after {sql}");
    }
}

#[test]
fn a_union_all_keeps_the_rows_before_its_offset() {
    let mut e = engine();
    for (sql, want) in [
        ("SELECT 1 UNION ALL SELECT 2 OFFSET 1", &["2"][..]),
        (
            "SELECT g FROM generate_series(1,3) g UNION ALL SELECT 9 OFFSET 2",
            &["3", "9"],
        ),
        (
            "SELECT g FROM generate_series(1,3) g UNION ALL SELECT 9 LIMIT 2 OFFSET 2",
            &["3", "9"],
        ),
    ] {
        assert_eq!(rows(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn the_where_and_the_target_list_run_row_by_row() {
    let mut e = engine();
    for sql in [
        "CREATE SEQUENCE z",
        "CREATE FUNCTION zv(i int) RETURNS bigint LANGUAGE plpgsql \
         AS $$ BEGIN RETURN nextval('z'); END $$",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        (
            "SELECT g, zv(g) FROM generate_series(1,4) g WHERE zv(g*10) % 2 = 0",
            &["2|3", "3|5", "4|7"][..],
        ),
        (
            "SELECT * FROM (SELECT zv(g) v FROM generate_series(1,4) g) s WHERE v % 2 = 0",
            &["8", "10"],
        ),
        ("SELECT currval('z')", &["11"]),
        (
            "SELECT x, zv(x) FROM unnest(ARRAY[1,2,3,4]) x WHERE zv(x*10) % 2 = 0",
            &["1|13", "2|15", "3|17", "4|19"],
        ),
        (
            "SELECT x, zv(x) FROM (VALUES (1),(2),(3),(4)) v(x) WHERE zv(x*10) % 2 = 0",
            &["1|21", "2|23", "3|25", "4|27"],
        ),
        (
            "SELECT i, zv(i) FROM tc WHERE zv(i*10) % 2 = 0",
            &["1|29", "2|31", "3|33", "4|35", "5|37"],
        ),
    ] {
        assert_eq!(rows(&mut e, sql), want, "{sql}");
    }
}
