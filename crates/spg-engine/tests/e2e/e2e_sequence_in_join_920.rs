//! A sequence beside other relations in one FROM list. PostgreSQL 18.6
//! reads it as a one-row relation there just as it does alone; SPG
//! answered `relation "s" does not exist` as soon as a second item
//! joined it. Expected rows are PG 18.6's answers to the same SQL.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

fn setup() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE SEQUENCE s",
        "CREATE SCHEMA sa",
        "CREATE TABLE sa.t (a int)",
        "CREATE SEQUENCE sa.s2 START 7",
        "CREATE TABLE t (a int)",
        "INSERT INTO t VALUES (1), (2)",
    ] {
        e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
    }
    e
}

#[test]
fn a_sequence_joins_tables_and_other_sequences() {
    let mut e = setup();
    assert_eq!(rows(&mut e, "SELECT 1 FROM s, sa.t"), Vec::<String>::new());
    assert_eq!(
        rows(&mut e, "SELECT 1 FROM sa.s2, sa.t"),
        Vec::<String>::new()
    );
    assert_eq!(rows(&mut e, "SELECT count(*) FROM s, sa.s2"), ["1"]);
    assert_eq!(
        rows(
            &mut e,
            "SELECT s.last_value, s2.last_value, s2.is_called FROM s, sa.s2"
        ),
        ["1|7|false"]
    );
    assert_eq!(
        rows(&mut e, "SELECT s.last_value, t.a FROM s, t ORDER BY t.a"),
        ["1|1", "1|2"]
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT x.last_value, t.a FROM s x JOIN t ON true ORDER BY t.a"
        ),
        ["1|1", "1|2"]
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT t.a, s.log_cnt FROM t LEFT JOIN s ON s.last_value = t.a ORDER BY t.a"
        ),
        ["1|0", "2|NULL"]
    );
}

#[test]
fn a_joined_sequence_reads_its_current_state() {
    let mut e = setup();
    rows(&mut e, "SELECT nextval('s')");
    rows(&mut e, "SELECT nextval('s')");
    assert_eq!(
        rows(
            &mut e,
            "SELECT t.a, s.last_value, s.is_called FROM t, s WHERE s.last_value = t.a"
        ),
        ["2|2|true"]
    );
}

#[test]
fn a_missing_relation_beside_a_sequence_is_named() {
    let mut e = setup();
    let got = format!("{:?}", e.execute("SELECT 1 FROM s, nosuch").unwrap_err());
    assert!(got.contains("nosuch"), "{got}");
}
