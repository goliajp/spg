//! An ORDER BY that an index answers walks only the keys the WHERE's
//! bounds on that column allow. It walked the whole index and filtered
//! each row: `WHERE id BETWEEN 3 AND 4 ORDER BY id` over 400,000 rows took
//! 216 ms where the same query without the ORDER BY took 0.65. The rows
//! expected below are PostgreSQL 18.6's.

use spg_engine::{CancelToken, Engine, QueryResult, StreamItem};

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

fn text(v: &spg_storage::Value<'_>) -> String {
    match v {
        spg_storage::Value::Null => "N".into(),
        v => spg_engine::eval::value_to_text(v),
    }
}

/// The first column of each row, through the path the server takes.
fn streamed(e: &Engine, sql: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    e.execute_readonly_select_streaming(sql, CancelToken::none(), |item| {
        if let StreamItem::Row(cells) = item {
            out.push(text(cells.get(0).expect("a first cell")));
        }
        Ok(())
    })
    .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    out.join(",")
}

fn executed(e: &mut Engine, sql: &str) -> String {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| text(&r.values[0]))
            .collect::<Vec<_>>()
            .join(","),
        other => panic!("{sql}: {other:?}"),
    }
}

fn read(e: &mut Engine, index: &str) -> i64 {
    let sql =
        format!("SELECT idx_tup_read FROM pg_stat_user_indexes WHERE indexrelname = '{index}'");
    executed(e, &sql).parse().unwrap()
}

fn fixture() -> Engine {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TABLE w (id int PRIMARY KEY, n int, b int)");
    ok(
        &mut e,
        "INSERT INTO w SELECT g, CASE WHEN g % 7 = 0 THEN NULL ELSE g % 50 END, g % 3 \
         FROM generate_series(1, 400) g",
    );
    ok(&mut e, "CREATE INDEX w_n ON w (n)");
    e
}

/// The rows, and how many index entries the walk read for them.
fn walked(e: &mut Engine, index: &str, sql: &str) -> (String, i64) {
    let before = read(e, index);
    let rows = streamed(e, sql);
    (rows, read(e, index) - before)
}

#[test]
fn a_range_on_the_order_column_bounds_the_walk() {
    let mut e = fixture();
    let cases = [
        (
            "SELECT id FROM w WHERE id BETWEEN 3 AND 9 ORDER BY id",
            "3,4,5,6,7,8,9",
            7,
        ),
        (
            "SELECT id FROM w WHERE id > 390 ORDER BY id DESC",
            "400,399,398,397,396,395,394,393,392,391",
            10,
        ),
        (
            "SELECT id FROM w WHERE id >= 10 AND id < 15 ORDER BY id DESC",
            "14,13,12,11,10",
            5,
        ),
        (
            "SELECT id FROM w WHERE id < 6 AND id <= 3 ORDER BY id",
            "1,2,3",
            3,
        ),
        (
            "SELECT id FROM w WHERE 395 < id ORDER BY id",
            "396,397,398,399,400",
            5,
        ),
        (
            "SELECT id FROM w WHERE id <= 5 ORDER BY id DESC",
            "5,4,3,2,1",
            5,
        ),
        (
            "SELECT id FROM w WHERE id BETWEEN '3' AND '8' ORDER BY id",
            "3,4,5,6,7,8",
            6,
        ),
        (
            "SELECT id FROM w WHERE id BETWEEN 3 AND 8 AND id <> 5 ORDER BY id",
            "3,4,6,7,8",
            6,
        ),
        (
            "SELECT id FROM w WHERE id BETWEEN 3 AND 30 ORDER BY id LIMIT 4 OFFSET 2",
            "5,6,7,8",
            6,
        ),
    ];
    for (sql, want, entries) in cases {
        let (rows, n) = walked(&mut e, "w_pkey", sql);
        assert_eq!((rows.as_str(), n), (want, entries), "{sql}");
        assert_eq!(executed(&mut e, sql), want, "{sql}");
    }
    // bounds that cannot meet read nothing and return nothing
    assert_eq!(
        walked(
            &mut e,
            "w_pkey",
            "SELECT id FROM w WHERE id > 15 AND id < 10 ORDER BY id"
        ),
        (String::new(), 0)
    );
    // a residual conjunct runs on what the range yields
    let (rows, n) = walked(
        &mut e,
        "w_pkey",
        "SELECT id FROM w WHERE id BETWEEN 100 AND 112 AND b = 1 ORDER BY id",
    );
    assert_eq!((rows.as_str(), n), ("100,103,106,109,112", 13));
}

#[test]
fn a_bound_that_does_not_hold_for_every_row_leaves_the_walk_whole() {
    let mut e = fixture();
    let (rows, n) = walked(
        &mut e,
        "w_pkey",
        "SELECT id FROM w WHERE id < 3 OR id > 398 ORDER BY id",
    );
    assert_eq!((rows.as_str(), n), ("1,2,399,400", 400));
    // NULL keys still come where the order puts them when nothing bounds
    // the column, and are left out when a bound does
    assert_eq!(
        streamed(
            &e,
            "SELECT n FROM w WHERE n IS NULL OR n < 1 ORDER BY n NULLS FIRST LIMIT 3"
        ),
        "N,N,N"
    );
    let (rows, n) = walked(
        &mut e,
        "w_n",
        "SELECT n FROM w WHERE n > 47 ORDER BY n NULLS FIRST",
    );
    assert_eq!(
        (rows.as_str(), n),
        ("48,48,48,48,48,48,48,49,49,49,49,49,49", 13)
    );
    assert_eq!(
        streamed(&e, "SELECT n FROM w WHERE n < 2 ORDER BY n DESC NULLS LAST"),
        "1,1,1,1,1,1,1,0,0,0,0,0,0,0"
    );
}
