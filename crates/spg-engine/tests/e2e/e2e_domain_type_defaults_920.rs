//! A domain's default is in `pg_type`, as PostgreSQL 18.6 keeps it:
//! `typdefault` is its text and `typdefaultbin` is set; SPG left both NULL
//! though information_schema.domains showed the default. Expected values
//! are from live PG.

use spg_engine::{Engine, QueryResult};

fn texts(e: &mut Engine, sql: &str) -> Vec<String> {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| match &r.values[0] {
                spg_storage::Value::Text(s) => s.to_string(),
                other => panic!("{sql}: expected Text, got {other:?}"),
            })
            .collect(),
        other => panic!("{sql}: expected Rows, got {other:?}"),
    }
}

#[test]
fn a_domain_default_is_in_pg_type() {
    let mut e = Engine::new();
    for sql in [
        "CREATE DOMAIN d1 AS int DEFAULT 5",
        "CREATE DOMAIN d2 AS text DEFAULT 'x' || 'y'",
        "CREATE DOMAIN d3 AS timestamptz DEFAULT now()",
        "CREATE DOMAIN d4 AS int",
    ] {
        e.execute(sql)
            .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    }
    let q = "SELECT concat_ws('|', typname, coalesce(typdefault, '-'), typdefaultbin IS NOT NULL) \
             FROM pg_type WHERE typname IN ('d1', 'd2', 'd3', 'd4') ORDER BY typname";
    assert_eq!(
        texts(&mut e, q),
        [
            "d1|5|t",
            "d2|('x'::text || 'y'::text)|t",
            "d3|now()|t",
            "d4|-|f"
        ]
    );
    e.execute("ALTER DOMAIN d4 SET DEFAULT 7").unwrap();
    e.execute("ALTER DOMAIN d1 DROP DEFAULT").unwrap();
    assert_eq!(
        texts(&mut e, q),
        [
            "d1|-|f",
            "d2|('x'::text || 'y'::text)|t",
            "d3|now()|t",
            "d4|7|t"
        ]
    );
}
