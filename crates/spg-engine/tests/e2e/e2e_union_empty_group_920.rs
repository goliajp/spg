//! 9.2.0 — a UNION whose grouped branch yields no row types that branch's
//! keys by their declared types, as PostgreSQL 18.6 does. SPG typed them
//! `text` when there was no row to read, so
//! `SELECT k, count(*) FROM t GROUP BY k UNION SELECT 1, 2` answered while
//! `t` had rows and was refused with "UNION types text and integer cannot be
//! matched" once it was empty. Expected values are PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

fn lines(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { rows, .. } =
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"))
    else {
        panic!("{sql}: expected rows");
    };
    rows.iter()
        .map(|r| {
            let cells: Vec<String> = r
                .values
                .iter()
                .map(spg_engine::eval::value_to_text)
                .collect();
            cells.join("|")
        })
        .collect()
}

#[test]
fn a_union_over_an_empty_group_keeps_its_declared_types() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (k int, v int, s text)").unwrap();
    for (sql, want) in [
        (
            "SELECT k, count(*) FROM t GROUP BY k UNION SELECT 1, 2",
            vec!["1|2"],
        ),
        (
            "SELECT k + 1, count(*) FROM t GROUP BY k + 1 UNION SELECT 1, 2",
            vec!["1|2"],
        ),
        (
            "SELECT s, count(*) FROM t GROUP BY s UNION SELECT 'x', 2",
            vec!["x|2"],
        ),
        (
            "SELECT k, sum(v) FROM t GROUP BY k HAVING sum(v) > 0 UNION ALL SELECT 1, 2 ORDER BY 1",
            vec!["1|2"],
        ),
        (
            "SELECT k, v, count(*) FROM t GROUP BY k, v UNION SELECT 1, 2, 3",
            vec!["1|2|3"],
        ),
    ] {
        assert_eq!(lines(&mut e, sql), want, "{sql}");
    }
    // a key whose declared type cannot meet the other branch's is refused
    let err = e
        .execute("SELECT s, count(*) FROM t GROUP BY s UNION SELECT 1, 2")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("UNION types text and integer cannot be matched"),
        "{err}"
    );
    e.execute("INSERT INTO t VALUES (5, 1, 'a'), (5, 2, 'b')")
        .unwrap();
    assert_eq!(
        lines(
            &mut e,
            "SELECT k, count(*) FROM t GROUP BY k UNION SELECT 1, 2 ORDER BY 1"
        ),
        ["1|2", "5|2"]
    );
}
