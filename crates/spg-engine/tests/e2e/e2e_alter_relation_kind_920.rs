//! 9.2.0 — `ALTER VIEW`, `ALTER MATERIALIZED VIEW` and `ALTER SEQUENCE`
//! reach only a relation of their kind, as on PostgreSQL 18.6: another
//! kind is refused with 42809 even under IF EXISTS, after the owner check,
//! while `ALTER TABLE` renames, re-owns and moves a view, a materialized
//! view or a sequence. SPG said such a relation did not exist, and the
//! IF EXISTS spellings of RENAME TO, OWNER TO and SET SCHEMA did nothing.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn an_alter_of_one_kind_refuses_another() {
    check(WRONG_KIND);
}

#[test]
fn alter_table_reaches_views_and_sequences() {
    check(ALTER_TABLE_REACHES);
}

#[test]
fn the_owner_is_checked_before_the_kind() {
    check(OWNER_FIRST);
}

const WRONG_KIND: &[(&str, &str)] = &[
    ("CREATE TABLE t1 (a int)", "CREATE TABLE"),
    ("CREATE TABLE t2 (a int)", "CREATE TABLE"),
    ("CREATE TABLE t3 (a int)", "CREATE TABLE"),
    ("CREATE TABLE t4 (a int)", "CREATE TABLE"),
    ("CREATE TABLE t5 (a int)", "CREATE TABLE"),
    ("CREATE TABLE t6 (a int)", "CREATE TABLE"),
    ("CREATE TABLE t7 (a int)", "CREATE TABLE"),
    ("CREATE TABLE t8 (a int)", "CREATE TABLE"),
    ("CREATE VIEW v1 AS SELECT 1 AS a", "CREATE VIEW"),
    ("CREATE VIEW v2 AS SELECT 1 AS a", "CREATE VIEW"),
    ("CREATE VIEW v3 AS SELECT 1 AS a", "CREATE VIEW"),
    ("CREATE VIEW v4 AS SELECT 1 AS a", "CREATE VIEW"),
    ("CREATE SEQUENCE s1", "CREATE SEQUENCE"),
    ("CREATE MATERIALIZED VIEW m1 AS SELECT 1 AS a", "SELECT 1"),
    ("ALTER VIEW t1 RENAME COLUMN a TO b", "ALTER VIEW"),
    (
        "ALTER VIEW t2 RENAME TO t2x",
        "ERROR:  42809: \"t2\" is not a view",
    ),
    (
        "ALTER VIEW t3 OWNER TO postgres",
        "ERROR:  42809: \"t3\" is not a view",
    ),
    (
        "ALTER VIEW t4 SET SCHEMA public",
        "ERROR:  42809: \"t4\" is not a view",
    ),
    (
        "ALTER VIEW t5 ALTER COLUMN a SET DEFAULT 1",
        "ERROR:  42809: \"t5\" is not a view",
    ),
    (
        "ALTER VIEW t6 SET (security_barrier = true)",
        "ERROR:  42809: \"t6\" is not a view",
    ),
    (
        "ALTER VIEW s1 RENAME TO s1x",
        "ERROR:  42809: \"s1\" is not a view",
    ),
    (
        "ALTER VIEW m1 RENAME TO m1x",
        "ERROR:  42809: \"m1\" is not a view",
    ),
    (
        "ALTER VIEW IF EXISTS t7 RENAME TO t7x",
        "ERROR:  42809: \"t7\" is not a view",
    ),
    (
        "ALTER VIEW nosuch RENAME TO z",
        "ERROR:  42P01: relation \"nosuch\" does not exist",
    ),
    ("ALTER TABLE v1 RENAME COLUMN a TO b", "ALTER TABLE"),
    ("ALTER TABLE v2 RENAME TO v2x", "ALTER TABLE"),
    ("ALTER TABLE v3 OWNER TO postgres", "ALTER TABLE"),
    (
        "ALTER SEQUENCE t8 RENAME TO t8x",
        "ERROR:  42809: \"t8\" is not a sequence",
    ),
    (
        "ALTER MATERIALIZED VIEW t8 RENAME TO t8y",
        "ERROR:  42809: \"t8\" is not a materialized view",
    ),
    (
        "ALTER MATERIALIZED VIEW v1 RENAME TO v1y",
        "ERROR:  42809: \"v1\" is not a materialized view",
    ),
    (
        "ALTER SEQUENCE v1 RENAME TO v1z",
        "ERROR:  42809: \"v1\" is not a sequence",
    ),
    (
        "SELECT string_agg(relname, ',' ORDER BY relname) FROM pg_class WHERE relnamespace = 'public'::regnamespace AND relkind IN ('r','v','S','m')",
        "m1,s1,t1,t2,t3,t4,t5,t6,t7,t8,v1,v2x,v3,v4",
    ),
    (
        "SELECT attname FROM pg_attribute WHERE attrelid IN ('t1'::regclass, 'v1'::regclass) AND attnum > 0 ORDER BY attrelid::regclass::text",
        "b\nb",
    ),
];
const ALTER_TABLE_REACHES: &[(&str, &str)] = &[
    ("CREATE TABLE t (a int)", "CREATE TABLE"),
    ("CREATE VIEW v AS SELECT 1 AS a", "CREATE VIEW"),
    ("CREATE SEQUENCE s", "CREATE SEQUENCE"),
    ("CREATE MATERIALIZED VIEW m AS SELECT 1 AS a", "SELECT 1"),
    ("CREATE SCHEMA sx", "CREATE SCHEMA"),
    (
        "ALTER SEQUENCE t INCREMENT 2",
        "ERROR:  42809: cannot open relation \"t\"\nDETAIL:  This operation is not supported for tables.",
    ),
    (
        "ALTER SEQUENCE v RESTART",
        "ERROR:  42809: cannot open relation \"v\"\nDETAIL:  This operation is not supported for views.",
    ),
    (
        "ALTER SEQUENCE IF EXISTS t RENAME TO tz",
        "ERROR:  42809: \"t\" is not a sequence",
    ),
    (
        "ALTER SEQUENCE IF EXISTS t SET SCHEMA sx",
        "ERROR:  42809: \"t\" is not a sequence",
    ),
    (
        "ALTER SEQUENCE t OWNER TO postgres",
        "ERROR:  42809: \"t\" is not a sequence",
    ),
    (
        "ALTER MATERIALIZED VIEW t OWNER TO postgres",
        "ERROR:  42809: \"t\" is not a materialized view",
    ),
    (
        "ALTER MATERIALIZED VIEW IF EXISTS s SET SCHEMA sx",
        "ERROR:  42809: \"s\" is not a materialized view",
    ),
    (
        "ALTER MATERIALIZED VIEW IF EXISTS nosuch RENAME TO z",
        "ALTER MATERIALIZED VIEW",
    ),
    (
        "ALTER MATERIALIZED VIEW IF EXISTS m RENAME TO m2",
        "ALTER MATERIALIZED VIEW",
    ),
    ("ALTER VIEW IF EXISTS v OWNER TO postgres", "ALTER VIEW"),
    (
        "ALTER VIEW IF EXISTS nosuch OWNER TO postgres",
        "ALTER VIEW",
    ),
    (
        "ALTER SEQUENCE IF EXISTS nosuch OWNER TO postgres",
        "ALTER SEQUENCE",
    ),
    (
        "ALTER SEQUENCE IF EXISTS s OWNER TO postgres",
        "ALTER SEQUENCE",
    ),
    ("ALTER TABLE m2 RENAME TO m3", "ALTER TABLE"),
    ("ALTER TABLE m3 OWNER TO postgres", "ALTER TABLE"),
    ("ALTER TABLE m3 SET SCHEMA sx", "ALTER TABLE"),
    ("ALTER TABLE v SET SCHEMA sx", "ALTER TABLE"),
    ("ALTER TABLE s SET SCHEMA sx", "ALTER TABLE"),
    ("ALTER TABLE IF EXISTS sx.v RENAME TO v5", "ALTER TABLE"),
    ("ALTER TABLE sx.s RENAME TO s5", "ALTER TABLE"),
    (
        "SELECT relname, relnamespace::regnamespace, relkind FROM pg_class WHERE relkind IN ('r','v','S','m') AND relnamespace IN ('public'::regnamespace, 'sx'::regnamespace) ORDER BY 1",
        "m3|sx|m\ns5|sx|S\nt|public|r\nv5|sx|v",
    ),
    ("SELECT matviewname, schemaname FROM pg_matviews", "m3|sx"),
    ("SELECT * FROM sx.m3", "1"),
    ("SELECT * FROM sx.v5", "1"),
    ("SELECT nextval('sx.s5')", "1"),
    ("CREATE TABLE ts (a serial, b int)", "CREATE TABLE"),
    (
        "ALTER SEQUENCE IF EXISTS ts_a_seq RESTART 5",
        "ALTER SEQUENCE",
    ),
    (
        "ALTER SEQUENCE IF EXISTS ts_a_seq OWNER TO postgres",
        "ALTER SEQUENCE",
    ),
    ("INSERT INTO ts (b) VALUES (1)", "INSERT 0 1"),
    ("SELECT a FROM ts", "5"),
];
const OWNER_FIRST: &[(&str, &str)] = &[
    ("CREATE TABLE t (a int)", "CREATE TABLE"),
    ("CREATE VIEW v AS SELECT 1 AS a", "CREATE VIEW"),
    ("CREATE SEQUENCE s", "CREATE SEQUENCE"),
    ("CREATE SCHEMA sx", "CREATE SCHEMA"),
    (
        "ALTER SEQUENCE IF EXISTS nosuch SET SCHEMA sx",
        "ALTER SEQUENCE",
    ),
    ("ALTER VIEW IF EXISTS nosuch SET SCHEMA sx", "ALTER VIEW"),
    (
        "ALTER MATERIALIZED VIEW IF EXISTS nosuch SET SCHEMA sx",
        "ALTER MATERIALIZED VIEW",
    ),
    ("ALTER TABLE IF EXISTS nosuch SET SCHEMA sx", "ALTER TABLE"),
    ("ALTER VIEW IF EXISTS nosch.v RENAME TO w", "ALTER VIEW"),
    (
        "ALTER VIEW nosch.v RENAME TO w",
        "ERROR:  3F000: schema \"nosch\" does not exist",
    ),
    (
        "ALTER VIEW t ENABLE RULE r",
        "ERROR:  42809: \"t\" is not a view",
    ),
    ("ALTER VIEW IF EXISTS v RENAME COLUMN a TO b", "ALTER VIEW"),
    (
        "ALTER VIEW IF EXISTS nosuch RENAME COLUMN a TO b",
        "ALTER VIEW",
    ),
    ("CREATE ROLE r14 LOGIN", "CREATE ROLE"),
    ("GRANT CREATE ON SCHEMA public TO r14", "GRANT"),
    ("SET ROLE r14", "SET"),
    (
        "ALTER TABLE v RENAME TO v2",
        "ERROR:  42501: must be owner of view v",
    ),
    (
        "ALTER TABLE s OWNER TO r14",
        "ERROR:  42501: must be owner of sequence s",
    ),
    (
        "ALTER TABLE v SET SCHEMA sx",
        "ERROR:  42501: must be owner of view v",
    ),
    (
        "ALTER VIEW t RENAME TO t2",
        "ERROR:  42501: must be owner of table t",
    ),
    (
        "ALTER SEQUENCE t RENAME TO t2",
        "ERROR:  42501: must be owner of table t",
    ),
    (
        "ALTER VIEW IF EXISTS v OWNER TO r14",
        "ERROR:  42501: must be owner of view v",
    ),
    ("RESET ROLE", "RESET"),
    (
        "SELECT attname FROM pg_attribute WHERE attrelid = 'v'::regclass AND attnum > 0",
        "b",
    ),
    ("CREATE VIEW vo AS SELECT 1 AS a", "CREATE VIEW"),
    ("CREATE SEQUENCE so", "CREATE SEQUENCE"),
    ("CREATE TYPE tyo AS (a int)", "CREATE TYPE"),
    ("CREATE SCHEMA sy", "CREATE SCHEMA"),
    ("SET ROLE r14", "SET"),
    (
        "ALTER VIEW vo SET SCHEMA sy",
        "ERROR:  42501: must be owner of view vo",
    ),
    (
        "ALTER SEQUENCE so SET SCHEMA sy",
        "ERROR:  42501: must be owner of sequence so",
    ),
    (
        "ALTER TYPE tyo SET SCHEMA sy",
        "ERROR:  42501: permission denied for schema sy",
    ),
    (
        "ALTER TABLE vo SET SCHEMA sy",
        "ERROR:  42501: must be owner of view vo",
    ),
    (
        "ALTER VIEW IF EXISTS t SET SCHEMA sy",
        "ERROR:  42501: must be owner of table t",
    ),
    ("RESET ROLE", "RESET"),
    ("SET ROLE r14", "SET"),
    ("CREATE VIEW v14 AS SELECT 1 AS a", "CREATE VIEW"),
    ("CREATE SEQUENCE s14", "CREATE SEQUENCE"),
    ("CREATE TYPE ty14 AS (a int)", "CREATE TYPE"),
    (
        "ALTER VIEW v14 SET SCHEMA sy",
        "ERROR:  42501: permission denied for schema sy",
    ),
    (
        "ALTER SEQUENCE s14 SET SCHEMA sy",
        "ERROR:  42501: permission denied for schema sy",
    ),
    (
        "ALTER TABLE v14 SET SCHEMA sy",
        "ERROR:  42501: permission denied for schema sy",
    ),
    (
        "ALTER TYPE ty14 SET SCHEMA sy",
        "ERROR:  42501: permission denied for schema sy",
    ),
    ("ALTER TABLE s14 RENAME TO s15", "ALTER TABLE"),
    (
        "ALTER TABLE v14 OWNER TO postgres",
        "ERROR:  42501: must be able to SET ROLE \"postgres\"",
    ),
    ("RESET ROLE", "RESET"),
    (
        "SELECT relname FROM pg_class WHERE relname IN ('s15','v14') ORDER BY 1",
        "s15\nv14",
    ),
    ("SET ROLE r14", "SET"),
    ("CREATE TABLE t14 (a int)", "CREATE TABLE"),
    (
        "ALTER TABLE t14 SET SCHEMA sy",
        "ERROR:  42501: permission denied for schema sy",
    ),
    ("RESET ROLE", "RESET"),
];
