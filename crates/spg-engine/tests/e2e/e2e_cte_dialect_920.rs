//! 9.2.0 — a WITH query in a MySQL session compares as MySQL does: the
//! CTE ran on an engine that spoke PostgreSQL, so `'a' = 'A'` was false
//! inside it and true outside.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn a_cte_speaks_the_sessions_dialect() {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    assert_eq!(one(&mut e, "SELECT 'a' = 'A'"), "true");
    assert_eq!(
        one(&mut e, "WITH w AS (SELECT 'a' = 'A' AS x) SELECT x FROM w"),
        "true"
    );
}
