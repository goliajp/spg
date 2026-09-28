//! 9.2.0 — `SELECT *` over a USING / NATURAL join whose side is a derived
//! table written with `*`.
//!
//! SPG refused it ("requires table sources with known schemas"); PostgreSQL
//! 18.6 expands the inner `*` and merges as for a table. Answers measured
//! there.

use spg_engine::{Engine, QueryResult};

fn answer(e: &mut Engine, sql: &str) -> String {
    let QueryResult::Rows { columns, rows } =
        e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"))
    else {
        panic!("{sql}: expected rows");
    };
    let head: Vec<String> = columns.into_iter().map(|c| c.name).collect();
    let body: Vec<String> = rows
        .iter()
        .map(|r| {
            r.values
                .iter()
                .map(spg_engine::eval::value_to_text)
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect();
    format!("{} / {}", head.join("|"), body.join(" "))
}

#[test]
fn a_derived_star_merges_like_a_table() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE ua (id int, v int)",
        "CREATE TABLE ub (id int, w int)",
        "INSERT INTO ua VALUES (1, 10), (2, 20)",
        "INSERT INTO ub VALUES (1, 100)",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        (
            "SELECT * FROM (SELECT * FROM ua) a JOIN ub USING (id)",
            "id|v|w / 1|10|100",
        ),
        (
            "SELECT * FROM (SELECT * FROM ua) a JOIN (SELECT * FROM ub) b USING (id)",
            "id|v|w / 1|10|100",
        ),
        (
            "SELECT * FROM (SELECT a.* FROM ua a, ub b WHERE a.id = b.id) x NATURAL JOIN ub",
            "id|v|w / 1|10|100",
        ),
        (
            "SELECT * FROM (SELECT b.*, a.v FROM ua a JOIN ub b ON a.id = b.id) x LEFT JOIN ua USING (id)",
            "id|w|v|v / 1|100|10|10",
        ),
    ] {
        assert_eq!(answer(&mut e, sql), want, "{sql}");
    }
}
