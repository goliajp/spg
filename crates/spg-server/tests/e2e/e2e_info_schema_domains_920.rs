//! Every `information_schema` column is typed as the domain PostgreSQL
//! 18.6 declares it over (SPG reported the base type: `name`, `integer`,
//! `text`), the five domains carry PostgreSQL's oids, and a view over a
//! catalog or an `information_schema` view prints its constants with the
//! column's type (`(table_name)::name = 'zt'::name`, `'r'::"char"`,
//! `(2200)::oid`). Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn information_schema_columns_are_typed_by_their_domains() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (sql, want) in [
        (
            "select format_type(a.atttypid, a.atttypmod), count(*) from pg_attribute a \
             join pg_class c on c.oid = a.attrelid join pg_namespace n on n.oid = c.relnamespace \
             where n.nspname = 'information_schema' and c.relkind = 'v' and a.attnum > 0 \
             group by 1 order by 2 desc, 1",
            vec![
                "information_schema.sql_identifier|448",
                "information_schema.character_data|90",
                "information_schema.cardinal_number|73",
                "information_schema.yes_or_no|48",
                "oid|5",
                "text[]|5",
                "information_schema.time_stamp|3",
                "name|3",
            ],
        ),
        (
            "select oid, typname, typbasetype::regtype from pg_type \
             where typnamespace = 'information_schema'::regnamespace and typtype = 'd' order by oid",
            vec![
                "13307|cardinal_number|integer",
                "13310|character_data|character varying",
                "13312|sql_identifier|name",
                "13318|time_stamp|timestamp with time zone",
                "13320|yes_or_no|character varying",
            ],
        ),
        (
            "select pg_typeof(table_name), pg_typeof(ordinal_position), pg_typeof(is_nullable), \
             pg_typeof(column_default) from information_schema.columns limit 1",
            vec![
                "information_schema.sql_identifier|information_schema.cardinal_number|\
                 information_schema.yes_or_no|information_schema.character_data",
            ],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}

#[test]
fn a_view_over_a_catalog_types_its_constants() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create view vz as select column_name from information_schema.columns \
         where table_name = 'zt'",
        "create view vc as select relname from pg_class \
         where relkind = 'r' and relnamespace = 2200 and relname like 'z%'",
        "create table dz (o oid, n name)",
        "create view vo as select o from dz where o = 5 and n like 'a%'",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select pg_get_viewdef('vz')",
            " SELECT column_name\n   FROM information_schema.columns\n  \
             WHERE ((table_name)::name = 'zt'::name);",
        ),
        (
            "select pg_get_viewdef('vc')",
            " SELECT relname\n   FROM pg_class\n  WHERE ((relkind = 'r'::\"char\") AND \
             (relnamespace = (2200)::oid) AND (relname ~~ 'z%'::text));",
        ),
        (
            "select pg_get_viewdef('vo')",
            " SELECT o\n   FROM dz\n  WHERE ((o = (5)::oid) AND (n ~~ 'a%'::text));",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), vec![want], "{sql}");
    }
}
