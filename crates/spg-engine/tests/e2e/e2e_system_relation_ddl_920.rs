//! 9.2.0 — a statement naming a system catalog or system view answers as
//! on PostgreSQL 18.6: a superuser may not drop, alter, truncate, index or
//! trigger a system catalog (`"pg_class" is a system catalog`) and may not
//! make a relation in pg_catalog, another role is told it must be the
//! owner, a view named as a table (or the other way) is said to be the
//! wrong kind, a superuser's comment on one is kept and read back, and
//! VACUUM, ANALYZE, LOCK, GRANT and REVOKE say what they skipped. SPG
//! answered every such statement with "does not exist", and `CREATE TABLE
//! pg_catalog.t` made `public.t`.

use spg_engine::Engine;

use crate::e2e_before_row_triggers_920::check;

#[test]
fn ddl_on_a_system_relation_answers_as_postgresql() {
    check(CASES);
}

#[test]
fn what_is_skipped_on_a_system_relation_is_said() {
    let mut e = Engine::new();
    for (sql, want) in WARNINGS {
        e.execute(sql)
            .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
        let got: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
        assert_eq!(got, *want, "{sql}");
    }
}

// information_schema is an ordinary schema: a superuser's relation is
// made there, not in public
#[test]
fn a_relation_written_into_information_schema_is_made_there() {
    check(INFO);
}

const CASES: &[(&str, &str)] = &[
    ("create role nob login", "CREATE ROLE"),
    ("create table t (a int)", "CREATE TABLE"),
    (
        "drop table pg_catalog.pg_class",
        "ERROR:  42501: permission denied: \"pg_class\" is a system catalog",
    ),
    (
        "drop table if exists pg_class",
        "ERROR:  42501: permission denied: \"pg_class\" is a system catalog",
    ),
    (
        "drop table pg_catalog.pg_tables",
        "ERROR:  42809: \"pg_tables\" is not a table\nHINT:  Use DROP VIEW to remove a view.",
    ),
    (
        "drop view pg_catalog.pg_class",
        "ERROR:  42809: \"pg_class\" is not a view\nHINT:  Use DROP TABLE to remove a table.",
    ),
    (
        "drop view pg_catalog.pg_tables, pg_catalog.pg_class",
        "ERROR:  42809: \"pg_class\" is not a view\nHINT:  Use DROP TABLE to remove a table.",
    ),
    (
        "drop table t, pg_catalog.pg_class",
        "ERROR:  42501: permission denied: \"pg_class\" is a system catalog",
    ),
    (
        "alter table pg_catalog.pg_class add column z int",
        "ERROR:  42501: permission denied: \"pg_class\" is a system catalog",
    ),
    (
        "alter table pg_class rename to pg_class2",
        "ERROR:  42501: permission denied: \"pg_class\" is a system catalog",
    ),
    (
        "alter table pg_catalog.pg_class owner to nob",
        "ERROR:  42501: permission denied: \"pg_class\" is a system catalog",
    ),
    (
        "alter view pg_catalog.pg_class rename to x",
        "ERROR:  42501: permission denied: \"pg_class\" is a system catalog",
    ),
    (
        "alter table information_schema.tables add column z int",
        "ERROR:  42809: ALTER action ADD COLUMN cannot be performed on relation \"tables\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "alter table pg_catalog.pg_tables alter column tablename set not null",
        "ERROR:  42809: ALTER action ALTER COLUMN ... SET NOT NULL cannot be performed on relation \"pg_tables\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "truncate pg_catalog.pg_class",
        "ERROR:  42501: permission denied: \"pg_class\" is a system catalog",
    ),
    (
        "truncate pg_catalog.pg_tables",
        "ERROR:  42809: \"pg_tables\" is not a table",
    ),
    (
        "create index on pg_catalog.pg_class (relname)",
        "ERROR:  42501: permission denied: \"pg_class\" is a system catalog",
    ),
    (
        "create index on pg_catalog.pg_tables (tablename)",
        "ERROR:  42809: cannot create index on relation \"pg_tables\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "create trigger tg before insert on pg_catalog.pg_class for each row execute function pg_catalog.now()",
        "ERROR:  42501: permission denied: \"pg_class\" is a system catalog",
    ),
    ("comment on table pg_catalog.pg_class is 'c'", "COMMENT"),
    ("comment on view pg_catalog.pg_tables is 'v'", "COMMENT"),
    (
        "comment on column pg_catalog.pg_class.relname is 'n'",
        "COMMENT",
    ),
    (
        "comment on column information_schema.tables.table_name is 'i'",
        "COMMENT",
    ),
    (
        "select obj_description('pg_catalog.pg_class'::regclass, 'pg_class'), obj_description('pg_catalog.pg_tables'::regclass, 'pg_class'), col_description('pg_catalog.pg_class'::regclass, 2), col_description('information_schema.tables'::regclass, 3)",
        "c|v|n|i",
    ),
    ("comment on table pg_catalog.pg_class is null", "COMMENT"),
    ("comment on view pg_catalog.pg_tables is null", "COMMENT"),
    (
        "comment on column pg_catalog.pg_class.relname is null",
        "COMMENT",
    ),
    (
        "comment on column information_schema.tables.table_name is null",
        "COMMENT",
    ),
    (
        "select obj_description('pg_catalog.pg_class'::regclass, 'pg_class'), obj_description('pg_catalog.pg_tables'::regclass, 'pg_class'), col_description('pg_catalog.pg_class'::regclass, 2), col_description('information_schema.tables'::regclass, 3)",
        "|||",
    ),
    (
        "comment on view pg_catalog.pg_class is 'x'",
        "ERROR:  42809: \"pg_class\" is not a view",
    ),
    (
        "comment on table pg_catalog.pg_tables is 'x'",
        "ERROR:  42809: \"pg_tables\" is not a table",
    ),
    (
        "comment on column pg_catalog.pg_class.nosuch is 'x'",
        "ERROR:  42703: column \"nosuch\" of relation \"pg_catalog.pg_class\" does not exist",
    ),
    (
        "comment on column pg_class.nosuch is 'x'",
        "ERROR:  42703: column \"nosuch\" of relation \"pg_class\" does not exist",
    ),
    ("vacuum pg_catalog.pg_class", "VACUUM"),
    ("analyze pg_catalog.pg_class", "ANALYZE"),
    ("begin", "BEGIN"),
    ("lock table pg_catalog.pg_class", "LOCK TABLE"),
    (
        "lock table pg_catalog.pg_tables in access exclusive mode",
        "LOCK TABLE",
    ),
    ("rollback", "ROLLBACK"),
    (
        "create table pg_catalog.ct (a int)",
        "ERROR:  42501: permission denied to create \"pg_catalog.ct\"\nDETAIL:  System catalog modifications are currently disallowed.",
    ),
    (
        "create view pg_catalog.cv as select 1",
        "ERROR:  42501: permission denied to create \"pg_catalog.cv\"\nDETAIL:  System catalog modifications are currently disallowed.",
    ),
    (
        "create sequence pg_catalog.cs",
        "ERROR:  42501: permission denied to create \"pg_catalog.cs\"\nDETAIL:  System catalog modifications are currently disallowed.",
    ),
    (
        "create type pg_catalog.cc as (a int)",
        "ERROR:  42501: permission denied to create \"pg_catalog.cc\"\nDETAIL:  System catalog modifications are currently disallowed.",
    ),
    (
        "select count(*) from pg_class where relname in ('ct', 'cv', 'cs', 'cc')",
        "0",
    ),
    ("grant select on t to nob", "GRANT"),
    ("set role nob", "SET"),
    (
        "drop table pg_catalog.pg_class",
        "ERROR:  42501: must be owner of table pg_class",
    ),
    (
        "drop table pg_catalog.pg_tables",
        "ERROR:  42809: \"pg_tables\" is not a table\nHINT:  Use DROP VIEW to remove a view.",
    ),
    (
        "drop view pg_catalog.pg_class",
        "ERROR:  42809: \"pg_class\" is not a view\nHINT:  Use DROP TABLE to remove a table.",
    ),
    (
        "drop view pg_catalog.pg_tables",
        "ERROR:  42501: must be owner of view pg_tables",
    ),
    (
        "drop view information_schema.tables",
        "ERROR:  42501: must be owner of view tables",
    ),
    (
        "alter table pg_catalog.pg_class add column z int",
        "ERROR:  42501: must be owner of table pg_class",
    ),
    (
        "alter table pg_catalog.pg_class rename to x",
        "ERROR:  42501: must be owner of table pg_class",
    ),
    (
        "alter view pg_catalog.pg_class rename to x",
        "ERROR:  42501: must be owner of table pg_class",
    ),
    (
        "alter view pg_catalog.pg_tables rename to x",
        "ERROR:  42501: must be owner of view pg_tables",
    ),
    (
        "alter table information_schema.tables add column z int",
        "ERROR:  42501: must be owner of view tables",
    ),
    (
        "truncate pg_catalog.pg_class",
        "ERROR:  42501: permission denied: \"pg_class\" is a system catalog",
    ),
    (
        "truncate pg_catalog.pg_tables",
        "ERROR:  42809: \"pg_tables\" is not a table",
    ),
    (
        "create index on pg_catalog.pg_class (relname)",
        "ERROR:  42501: must be owner of table pg_class",
    ),
    (
        "create index on pg_catalog.pg_tables (tablename)",
        "ERROR:  42501: must be owner of view pg_tables",
    ),
    (
        "create trigger tg before insert on pg_catalog.pg_class for each row execute function pg_catalog.now()",
        "ERROR:  42501: permission denied: \"pg_class\" is a system catalog",
    ),
    (
        "create trigger tg instead of insert on pg_catalog.pg_tables for each row execute function pg_catalog.now()",
        "ERROR:  42501: permission denied for view pg_tables",
    ),
    (
        "comment on table pg_catalog.pg_class is 'x'",
        "ERROR:  42501: must be owner of table pg_class",
    ),
    (
        "comment on view pg_catalog.pg_tables is 'x'",
        "ERROR:  42501: must be owner of view pg_tables",
    ),
    (
        "comment on column pg_catalog.pg_class.relname is 'x'",
        "ERROR:  42501: must be owner of relation pg_class",
    ),
    (
        "comment on column pg_catalog.pg_class.nosuch is 'x'",
        "ERROR:  42703: column \"nosuch\" of relation \"pg_catalog.pg_class\" does not exist",
    ),
    (
        "comment on table pg_catalog.pg_tables is 'x'",
        "ERROR:  42809: \"pg_tables\" is not a table",
    ),
    ("vacuum pg_catalog.pg_class", "VACUUM"),
    ("analyze pg_catalog.pg_tables", "ANALYZE"),
    ("begin", "BEGIN"),
    (
        "lock table pg_catalog.pg_class in access share mode",
        "LOCK TABLE",
    ),
    (
        "lock table pg_catalog.pg_tables in access share mode",
        "LOCK TABLE",
    ),
    (
        "lock table t, pg_catalog.pg_class in access share mode",
        "LOCK TABLE",
    ),
    ("rollback", "ROLLBACK"),
    ("begin", "BEGIN"),
    (
        "lock table pg_catalog.pg_class",
        "ERROR:  42501: permission denied for table pg_class",
    ),
    ("rollback", "ROLLBACK"),
    ("begin", "BEGIN"),
    (
        "lock table pg_catalog.pg_tables in row exclusive mode",
        "ERROR:  42501: permission denied for view pg_tables",
    ),
    ("rollback", "ROLLBACK"),
    ("begin", "BEGIN"),
    (
        "lock table pg_catalog.pg_authid in access share mode",
        "ERROR:  42501: permission denied for table pg_authid",
    ),
    ("rollback", "ROLLBACK"),
    (
        "lock table pg_catalog.pg_class in access share mode",
        "ERROR:  25P01: LOCK TABLE can only be used in transaction blocks",
    ),
    (
        "grant select on pg_catalog.pg_authid to nob",
        "ERROR:  42501: permission denied for table pg_authid",
    ),
    (
        "create table pg_catalog.ct (a int)",
        "ERROR:  42501: permission denied for schema pg_catalog",
    ),
    (
        "create table information_schema.ct (a int)",
        "ERROR:  42501: permission denied for schema information_schema",
    ),
    ("reset role", "RESET"),
];

const WARNINGS: &[(&str, &[&str])] = &[
    ("create role nob login", &[]),
    (
        "vacuum pg_catalog.pg_tables",
        &["skipping \"pg_tables\" --- cannot vacuum non-tables or special system tables"],
    ),
    (
        "analyze pg_catalog.pg_tables",
        &["skipping \"pg_tables\" --- cannot analyze non-tables or special system tables"],
    ),
    ("vacuum pg_catalog.pg_class", &[]),
    ("set role nob", &[]),
    (
        "vacuum pg_catalog.pg_class",
        &["permission denied to vacuum \"pg_class\", skipping it"],
    ),
    (
        "analyze pg_catalog.pg_tables",
        &["permission denied to analyze \"pg_tables\", skipping it"],
    ),
    (
        "grant select on pg_catalog.pg_class to nob",
        &["no privileges were granted for \"pg_class\""],
    ),
    (
        "grant select (relname, relkind) on pg_catalog.pg_class to nob",
        &[
            "no privileges were granted for column \"relname\" of relation \"pg_class\"",
            "no privileges were granted for column \"relkind\" of relation \"pg_class\"",
        ],
    ),
    (
        "revoke select on pg_catalog.pg_tables from public",
        &[
            "no privileges could be revoked for \"pg_tables\"",
            "no privileges could be revoked for column \"schemaname\" of relation \"pg_tables\"",
            "no privileges could be revoked for column \"tablename\" of relation \"pg_tables\"",
            "no privileges could be revoked for column \"tableowner\" of relation \"pg_tables\"",
            "no privileges could be revoked for column \"tablespace\" of relation \"pg_tables\"",
            "no privileges could be revoked for column \"hasindexes\" of relation \"pg_tables\"",
            "no privileges could be revoked for column \"hasrules\" of relation \"pg_tables\"",
            "no privileges could be revoked for column \"hastriggers\" of relation \"pg_tables\"",
            "no privileges could be revoked for column \"rowsecurity\" of relation \"pg_tables\"",
        ],
    ),
    (
        "revoke select on pg_catalog.pg_class from public",
        &[
            "no privileges could be revoked for \"pg_class\"",
            "no privileges could be revoked for column \"tableoid\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"cmax\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"xmax\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"cmin\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"xmin\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"ctid\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"oid\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relname\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relnamespace\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"reltype\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"reloftype\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relowner\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relam\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relfilenode\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"reltablespace\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relpages\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"reltuples\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relallvisible\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relallfrozen\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"reltoastrelid\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relhasindex\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relisshared\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relpersistence\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relkind\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relnatts\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relchecks\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relhasrules\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relhastriggers\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relhassubclass\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relrowsecurity\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relforcerowsecurity\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relispopulated\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relreplident\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relispartition\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relrewrite\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relfrozenxid\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relminmxid\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relacl\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"reloptions\" of relation \"pg_class\"",
            "no privileges could be revoked for column \"relpartbound\" of relation \"pg_class\"",
        ],
    ),
    ("reset role", &[]),
];

const INFO: &[(&str, &str)] = &[
    ("create table information_schema.ct (a int)", "CREATE TABLE"),
    ("insert into information_schema.ct values (1)", "INSERT 0 1"),
    (
        "select n.nspname, c.relname from pg_class c join pg_namespace n on n.oid = c.relnamespace where c.relname = 'ct'",
        "information_schema|ct",
    ),
    (
        "select count(*) from ct",
        "ERROR:  relation \"ct\" does not exist",
    ),
    (
        "create view information_schema.cv as select 1 as x",
        "CREATE VIEW",
    ),
    ("drop table information_schema.ct", "DROP TABLE"),
    ("drop view information_schema.cv", "DROP VIEW"),
];
