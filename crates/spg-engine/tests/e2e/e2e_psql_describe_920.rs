//! 9.2.0 — what psql's `\d` and `\d+` ask of a table answers as on
//! PostgreSQL 18.6: `pg_catalog.unnest(…)` and other functions written
//! with `pg_catalog.` in FROM (a syntax error before), a table's oid
//! passed as a string literal to `pg_partition_ancestors` (`'16397'`,
//! read as a name before), and `pg_get_statisticsobjdef_columns`.
//!
//! Each statement's expected text is PostgreSQL 18.6's output for it, as
//! psql prints it unaligned: rows `|`-joined with `t` / `f` and NULL empty,
//! an error as `ERROR:  <SQLSTATE>: <message>`, a command by its tag.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn shown(v: &Value<'_>) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
        other => spg_engine::eval::value_to_text(other),
    }
}

fn run(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| r.values.iter().map(shown).collect::<Vec<_>>().join("|"))
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            format!("ERROR:  {code}: {msg}")
        }
    }
}

#[test]
fn what_psql_describe_asks_answers_as_postgres() {
    let mut e = Engine::new();
    for (sql, want) in CASES {
        let got = run(&mut e, sql);
        let tag = want.starts_with(|c: char| c.is_ascii_uppercase())
            && want
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ');
        if tag {
            assert!(!got.starts_with("ERROR"), "{sql}: {got}");
        } else {
            assert_eq!(&got, want, "{sql}");
        }
    }
    // text that is not a literal names a relation, digits or not
    let got = run(
        &mut e,
        "SELECT count(*) FROM pg_partition_ancestors((SELECT oid::text FROM pg_class \
         WHERE relname = 'pt1'))",
    );
    let oid = run(&mut e, "SELECT oid FROM pg_class WHERE relname = 'pt1'");
    assert_eq!(
        got,
        format!("ERROR:  42P01: relation \"{oid}\" does not exist")
    );
    // a literal reads them as the oid, as psql passes it
    let sql = format!("SELECT relid::text FROM pg_partition_ancestors('{oid}') ORDER BY 1");
    assert_eq!(run(&mut e, &sql), "pt\npt1");
}

const CASES: &[(&str, &str)] = &[
    (
        "CREATE TABLE dd (a int PRIMARY KEY, b text, c int)",
        "CREATE TABLE",
    ),
    (
        "CREATE STATISTICS dst (ndistinct) ON a, b FROM dd",
        "CREATE STATISTICS",
    ),
    (
        "CREATE STATISTICS \"Dst2\" ON c, a FROM dd",
        "CREATE STATISTICS",
    ),
    (
        "CREATE TABLE pt (a int) PARTITION BY RANGE (a)",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE",
    ),
    (
        "SELECT stxname, pg_get_statisticsobjdef_columns(oid) FROM pg_statistic_ext ORDER BY 1",
        "Dst2|a, c\ndst|a, b",
    ),
    ("SELECT pg_get_statisticsobjdef_columns(0) IS NULL", "t"),
    ("SELECT x FROM pg_catalog.unnest(ARRAY[1, 2]) x", "1\n2"),
    (
        "SELECT array(SELECT 'toast.' || x FROM pg_catalog.unnest(ARRAY['a=1', 'b=2']) x)",
        "{toast.a=1,toast.b=2}",
    ),
    ("SELECT count(*) FROM pg_catalog.generate_series(1, 3)", "3"),
    (
        "SELECT relid::text FROM pg_partition_ancestors('pt1') ORDER BY 1",
        "pt\npt1",
    ),
    ("SELECT count(*) FROM pg_partition_ancestors('dd')", "0"),
    ("SELECT count(*) FROM pg_partition_tree('pt')", "2"),
    (
        "SELECT * FROM pg_partition_tree('nosuch')",
        "ERROR:  42P01: relation \"nosuch\" does not exist",
    ),
    ("SELECT count(*) FROM pg_partition_ancestors(NULL)", "0"),
    ("SELECT count(*) FROM pg_partition_ancestors(999999)", "0"),
];
