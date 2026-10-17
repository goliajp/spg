//! 9.2.0 — a sort key that is a select-list item is that item, evaluated
//! once per row, as PostgreSQL 18.6 evaluates it: `ORDER BY 1` over
//! `nextval(…)` advanced the sequence twice a row on several paths.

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

#[test]
fn a_sort_key_that_is_an_item_runs_once() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (id int)",
        "INSERT INTO t VALUES (1),(2),(3)",
    ] {
        e.execute(sql).unwrap();
    }
    let cases: &[(&str, &[&str], &str)] = &[
        (
            "FROM generate_series(1,3) ORDER BY 1",
            &["1", "2", "3"],
            "3",
        ),
        (
            "FROM unnest(ARRAY[1,2,3]) ORDER BY 1",
            &["1", "2", "3"],
            "3",
        ),
        (
            "FROM (VALUES (1),(2),(3)) v(x) ORDER BY 1",
            &["1", "2", "3"],
            "3",
        ),
        (
            "FROM (SELECT id FROM t) q ORDER BY 1",
            &["1", "2", "3"],
            "3",
        ),
        ("FROM t, t AS u ORDER BY 1 LIMIT 2", &["1", "2"], "9"),
        ("FROM t ORDER BY 1", &["1", "2", "3"], "3"),
        ("FROM t ORDER BY 1 LIMIT 2", &["1", "2"], "3"),
        ("ORDER BY 1", &["1"], "1"),
        (
            "FROM generate_series(1,3) ORDER BY nextval('{s}')",
            &["1", "2", "3"],
            "3",
        ),
    ];
    for (n, (tail, want, last)) in cases.iter().enumerate() {
        let seq = format!("q{n}");
        e.execute(&format!("CREATE SEQUENCE {seq}")).unwrap();
        let sql = format!("SELECT nextval('{seq}') {}", tail.replace("{s}", &seq));
        assert_eq!(rows(&mut e, &sql), *want, "{sql}");
        assert_eq!(
            rows(&mut e, &format!("SELECT currval('{seq}')")),
            [*last],
            "{sql}"
        );
    }
    let tagged: &[(&str, &[&str], &str)] = &[
        (
            "SELECT DISTINCT nextval('{s}') FROM t ORDER BY 1",
            &["1", "2", "3"],
            "3",
        ),
        (
            "SELECT id, nextval('{s}') FROM t ORDER BY 2 DESC",
            &["3|3", "2|2", "1|1"],
            "3",
        ),
        (
            "SELECT nextval('{s}') AS n FROM t ORDER BY n DESC",
            &["3", "2", "1"],
            "3",
        ),
    ];
    for (n, (sql, want, last)) in tagged.iter().enumerate() {
        let seq = format!("d{n}");
        e.execute(&format!("CREATE SEQUENCE {seq}")).unwrap();
        let sql = sql.replace("{s}", &seq);
        assert_eq!(rows(&mut e, &sql), *want, "{sql}");
        assert_eq!(
            rows(&mut e, &format!("SELECT currval('{seq}')")),
            [*last],
            "{sql}"
        );
    }
}
