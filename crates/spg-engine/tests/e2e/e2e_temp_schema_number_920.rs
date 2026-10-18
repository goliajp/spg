//! A session's temporary schema is `pg_temp_N` with N its backend slot
//! number, the lowest free one, as in PG; not the connection's id.

use spg_engine::{Engine, QueryResult};

fn cells(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join(","),
        other => panic!("{sql}: {other:?}"),
    }
}

const LISTED: &str = "SELECT nspname FROM pg_namespace WHERE nspname LIKE 'pg_temp%' ORDER BY 1";

#[test]
fn temp_schemas_take_the_lowest_free_slot_number() {
    let mut e = Engine::new();
    e.set_current_session(875_631);
    e.execute("CREATE TEMP TABLE a(i int)").unwrap();
    e.set_current_session(875_632);
    e.execute("CREATE TEMP TABLE b(i int)").unwrap();
    assert_eq!(cells(&mut e, LISTED), "pg_temp_1,pg_temp_2");
    assert_eq!(
        cells(&mut e, "SELECT pg_my_temp_schema()::regnamespace"),
        "pg_temp_2"
    );
    assert_eq!(
        cells(
            &mut e,
            "SELECT n.nspname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE c.relname = 'b'"
        ),
        "pg_temp_2"
    );
    let err = e
        .execute("ALTER TABLE b SET LOGGED")
        .unwrap_err()
        .to_string();
    assert!(err.contains("pg_temp_2"), "{err}");
    e.end_session(875_631);
    e.set_current_session(875_633);
    e.execute("CREATE TEMP TABLE c(i int)").unwrap();
    assert_eq!(
        cells(&mut e, "SELECT pg_my_temp_schema()::regnamespace"),
        "pg_temp_1"
    );
    assert_eq!(cells(&mut e, "SELECT count(*) FROM c"), "0");
    // the slot's previous holder left nothing behind in it
    assert_eq!(
        cells(&mut e, "SELECT count(*) FROM pg_class WHERE relname = 'a'"),
        "0"
    );
    e.set_current_session(875_632);
    assert_eq!(cells(&mut e, "SELECT count(*) FROM b"), "0");
    assert_eq!(cells(&mut e, LISTED), "pg_temp_1,pg_temp_2");
}
