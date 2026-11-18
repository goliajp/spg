//! A string literal beside a vector distance is read as the vector column's
//! type once, before the rows. What the statement answers stays what
//! PostgreSQL 18.6 with pgvector answers: a halfvec column still rounds the
//! literal to half precision, and a malformed or mis-sized literal fails
//! with the same words.

use spg_engine::{Engine, QueryResult};

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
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

fn fixture() -> Engine {
    let mut e = Engine::new();
    ok(
        &mut e,
        "CREATE TABLE dv (id int, v vector(3), h halfvec(3))",
    );
    ok(
        &mut e,
        "INSERT INTO dv VALUES (1, '[1,2,3]', '[1,2,3]'), (2, '[0.1,0.2,0.3]', '[0.1,0.2,0.3]')",
    );
    e
}

#[test]
fn each_distance_answers_as_pgvector_does() {
    let mut e = fixture();
    assert_eq!(
        rows(
            &mut e,
            "SELECT id, v <-> '[0.5,0.5,0.5]', h <-> '[0.5,0.5,0.5]', v <=> '[1,0,0]', \
             v <#> '[1,1,1]'::vector FROM dv ORDER BY id"
        ),
        [
            "1|2.958039891549808|2.958039891549808|0.7327387580875756|-6",
            "2|0.5385165006363984|0.5385436726378435|0.7327387546740017|-0.6000000238418579",
        ]
    );
    assert_eq!(
        rows(&mut e, "SELECT id FROM dv WHERE v <-> '[1,2,3]' < 0.1"),
        ["1"]
    );
}

#[test]
fn a_qualified_column_of_another_table_is_not_the_vector() {
    let mut e = fixture();
    ok(&mut e, "CREATE EXTENSION pg_trgm");
    ok(&mut e, "CREATE TABLE tt (v text)");
    ok(&mut e, "INSERT INTO tt VALUES ('abc')");
    // tt.v is text: its <-> is the trigram distance, whatever dv.v is
    let alone = rows(&mut e, "SELECT v <-> '[1,2,3]' FROM tt");
    assert_eq!(
        rows(
            &mut e,
            "SELECT o.v <-> '[1,2,3]' FROM dv d, tt o WHERE d.id = 1"
        ),
        alone
    );
}

#[test]
fn a_bad_literal_fails_as_it_did() {
    let mut e = fixture();
    for (sql, words) in [
        (
            "SELECT id FROM dv ORDER BY v <-> '[1,2]' LIMIT 1",
            "different vector dimensions 3 and 2",
        ),
        (
            "SELECT id FROM dv ORDER BY v <-> '[a]' LIMIT 1",
            "invalid input syntax for type vector: \\\"[a]\\\"",
        ),
    ] {
        let err = format!("{:?}", e.execute(sql).unwrap_err());
        assert!(err.contains(words), "{sql}: {err}");
    }
}
