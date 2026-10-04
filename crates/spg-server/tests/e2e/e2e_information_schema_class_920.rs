//! 9.2.0 — `information_schema`'s relations are in `pg_class` and
//! `pg_attribute` and are reached by `::regclass`, and the schema has
//! PostgreSQL's oid, as on PostgreSQL.
//!
//! SPG answered queries on `information_schema.tables` and the rest but
//! listed none of the 69 in `pg_class`, so a tool enumerating the catalogs
//! saw an empty schema; `'information_schema.tables'::regclass` answered
//! that the relation does not exist. A catalog view also listed the six
//! system columns only a table has. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn information_schema_relations_are_in_the_catalogs() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = 'information_schema'",
            "69",
        ),
        (
            "SELECT 'information_schema.tables'::regclass::text || '|' \
             || 'information_schema.tables'::regclass::oid || '|' || 13510::regclass::text",
            "information_schema.tables|13510|information_schema.tables",
        ),
        (
            "SELECT oid FROM pg_namespace WHERE nspname = 'information_schema'",
            "13293",
        ),
        (
            "SELECT typnamespace FROM pg_type WHERE typname = 'cardinal_number'",
            "13293",
        ),
        (
            "SELECT relnatts FROM pg_class WHERE oid = 'information_schema.tables'::regclass",
            "12",
        ),
        (
            "SELECT count(*) FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid \
             WHERE c.relnamespace = 13293 AND a.attnum > 0",
            "696",
        ),
        (
            "SELECT string_agg(attname, ',' ORDER BY attnum) FROM pg_attribute \
             WHERE attrelid = 'information_schema.schemata'::regclass AND attnum > 0",
            "catalog_name,schema_name,schema_owner,default_character_set_catalog,\
             default_character_set_schema,default_character_set_name,sql_path",
        ),
        (
            "SELECT (SELECT count(*) FROM pg_attribute WHERE attrelid = 'pg_views'::regclass \
             AND attnum < 0) || ',' || (SELECT count(*) FROM pg_attribute \
             WHERE attrelid = 'information_schema.sql_features'::regclass AND attnum < 0)",
            "0,6",
        ),
        (
            "SELECT count(*) FROM (SELECT oid FROM pg_class GROUP BY oid HAVING count(*) > 1) d",
            "0",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
