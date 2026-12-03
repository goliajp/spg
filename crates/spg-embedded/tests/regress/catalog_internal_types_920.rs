//! 9.2.0 — catalog columns PostgreSQL 18.6 types as its statistics and
//! expression internals: pg_statistic_ext_data and pg_stats_ext said text,
//! and pg_typeof called a pg_node_tree column text. Expected values are
//! PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

fn text(db: &mut Database, sql: &str) -> String {
    match db.query(sql).unwrap()[0][0].clone() {
        Value::Text(s) => s.to_string(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_catalog_column_has_the_internal_type_postgresql_gives_it() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE ptq (a int DEFAULT 5)").unwrap();
    db.execute("CREATE VIEW ptv AS SELECT 1 AS x").unwrap();
    for (sql, want) in [
        (
            "SELECT string_agg(c.relname || '.' || a.attname || '=' || \
             format_type(a.atttypid, a.atttypmod), ', ' ORDER BY 1) FROM pg_attribute a \
             JOIN pg_class c ON c.oid = a.attrelid \
             WHERE c.relname IN ('pg_statistic_ext_data', 'pg_stats_ext') AND a.attname \
             IN ('stxdndistinct', 'stxddependencies', 'stxdmcv', 'n_distinct', 'dependencies')",
            "pg_statistic_ext_data.stxdndistinct=pg_ndistinct, \
             pg_statistic_ext_data.stxddependencies=pg_dependencies, \
             pg_statistic_ext_data.stxdmcv=pg_mcv_list, pg_stats_ext.n_distinct=pg_ndistinct, \
             pg_stats_ext.dependencies=pg_dependencies",
        ),
        (
            "SELECT pg_typeof(ev_qual)::text || ' ' || pg_typeof(ev_action)::text \
             FROM pg_rewrite WHERE ev_class = 'ptv'::regclass",
            "pg_node_tree pg_node_tree",
        ),
        (
            "SELECT pg_typeof(adbin)::text FROM pg_attrdef WHERE adrelid = 'ptq'::regclass",
            "pg_node_tree",
        ),
    ] {
        assert_eq!(text(&mut db, sql), want, "{sql}");
    }
}
