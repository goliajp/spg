//! 9.2.0 — PostgreSQL's `AND` / `OR` keep their reading: three-valued, a
//! non-boolean operand refused, a run-time error on the right spared only
//! when the left decides.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn cell(v: &Value<'_>) -> String {
    match v {
        Value::Null => "NULL".into(),
        other => spg_engine::eval::value_to_text(other),
    }
}

fn render(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| r.values.iter().map(cell).collect::<Vec<_>>().join(","))
            .collect::<Vec<_>>()
            .join("|"),
        Ok(other) => panic!("{sql}: expected rows, got {other:?}"),
        Err(err) => format!("E:{err}"),
    }
}

#[test]
fn the_pg_dialect_and_or_are_unchanged() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE pa (i int)").unwrap();
    e.execute("INSERT INTO pa VALUES (1), (2)").unwrap();
    let cases = [
        (
            "SELECT NULL AND false, NULL OR true, NULL AND true, true OR NULL",
            "false,true,NULL,true",
        ),
        ("SELECT false AND (1/0 = 1)", "false"),
        (
            "SELECT 1 AND true",
            "E:eval: type mismatch: argument of AND must be type boolean, not type integer",
        ),
        ("SELECT i FROM pa WHERE i > 5 AND (i/0 = 1)", ""),
        (
            "SELECT i FROM pa WHERE i > 1 OR (i/0 = 1) ORDER BY i",
            "E:eval: division by zero",
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(render(&mut e, sql), want, "{sql}");
    }
}
