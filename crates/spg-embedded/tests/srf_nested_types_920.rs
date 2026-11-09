//! 9.2.0 — a set-returning call inside another expression keeps its type:
//! `date_trunc('day', generate_series(t1, t2, '1 day'))` over timestamptz
//! bounds is a timestamptz series, shown in the session's zone, and
//! `extract(hour …)` reads the session's clock. SPG typed the expanded
//! value as a timestamp, so it printed the UTC wall clock without an
//! offset and extracted UTC hours. Answers are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn a_nested_set_returning_call_keeps_its_type() {
    let mut db = Database::open_in_memory();
    db.execute("SET timezone = 'America/New_York'").unwrap();
    let mut wrong = Vec::new();
    for (sql, want) in [
        (
            "select pg_typeof(generate_series('2024-03-09'::timestamptz, '2024-03-11'::timestamptz, '1 day'))",
            "timestamp with time zone;timestamp with time zone;timestamp with time zone",
        ),
        (
            "select generate_series('2024-03-09'::timestamptz, '2024-03-11'::timestamptz, '1 day')::text",
            "2024-03-09 00:00:00-05;2024-03-10 00:00:00-05;2024-03-11 00:00:00-04",
        ),
        (
            "select date_trunc('day', generate_series('2024-03-09'::timestamptz, '2024-03-10'::timestamptz, '1 day'))",
            "2024-03-09 00:00:00-05;2024-03-10 00:00:00-05",
        ),
        (
            "select generate_series('2024-03-09'::timestamp, '2024-03-10'::timestamp, '1 day')::text",
            "2024-03-09 00:00:00;2024-03-10 00:00:00",
        ),
        (
            "select pg_typeof(unnest(array['2024-01-01 10:00+00'::timestamptz]))",
            "timestamp with time zone",
        ),
        (
            "select unnest(array['2024-01-01 10:00+00'::timestamptz])::text",
            "2024-01-01 05:00:00-05",
        ),
        (
            "select extract(hour from generate_series('2024-03-09 12:00+00'::timestamptz, '2024-03-09 12:00+00'::timestamptz, '1 hour'))",
            "7",
        ),
    ] {
        let got: Vec<String> = db
            .query(&format!("SELECT x::text FROM ({sql}) s(x)"))
            .unwrap()
            .into_iter()
            .map(|r| match &r[0] {
                Value::Text(s) => s.to_string(),
                other => format!("{other:?}"),
            })
            .collect();
        if got.join(";") != want {
            wrong.push(format!("{sql}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
