//! A view over a system relation is written back with the name the
//! statement gave it, as PostgreSQL 18.6 writes it: SPG wrote the
//! internal key it holds the relation under (`FROM __spg_info_columns
//! columns`), and a dump of such a view could not be restored. Expected
//! texts are from live PG.

use spg_engine::{Engine, QueryResult};

fn viewdef(e: &mut Engine, view: &str) -> String {
    let sql = format!("SELECT pg_get_viewdef('{view}'::regclass)");
    match e
        .execute(&sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => match &rows[0].values[0] {
            spg_storage::Value::Text(s) => s.to_string(),
            other => panic!("{sql}: expected Text, got {other:?}"),
        },
        other => panic!("{sql}: expected Rows, got {other:?}"),
    }
}

#[test]
fn a_system_relation_is_written_as_it_was_named() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE zt (a int)",
        "CREATE VIEW zd AS SELECT column_name FROM information_schema.columns",
        "CREATE VIEW ze AS SELECT c.column_name, t.table_type FROM information_schema.columns c \
         JOIN information_schema.tables t USING (table_name)",
        "CREATE VIEW zg AS SELECT relname FROM pg_catalog.pg_class",
        "CREATE VIEW zh AS SELECT count(*) FROM information_schema.schemata s",
    ] {
        e.execute(sql)
            .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    }
    assert!(
        viewdef(&mut e, "zd").ends_with("FROM information_schema.columns;"),
        "{}",
        viewdef(&mut e, "zd")
    );
    let ze = viewdef(&mut e, "ze");
    assert!(
        ze.contains(
            "FROM (information_schema.columns c\n     JOIN information_schema.tables t USING (table_name))"
        ),
        "{ze}"
    );
    assert!(
        viewdef(&mut e, "zg").ends_with("FROM pg_class;"),
        "{}",
        viewdef(&mut e, "zg")
    );
    assert!(
        viewdef(&mut e, "zh").ends_with("FROM information_schema.schemata s;"),
        "{}",
        viewdef(&mut e, "zh")
    );
}
