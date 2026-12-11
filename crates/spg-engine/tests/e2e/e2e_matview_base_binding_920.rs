//! A materialized view reads the relations its body named when it was
//! made: a REFRESH under another search path, a rename or a move of the
//! base, and a new relation under the old name leave it on them. A body
//! that reads a view, a sequence or a catalog refreshes from what they
//! show now. Answers are PostgreSQL 18.6's.

use crate::harness_920::check;

macro_rules! concat_agg {
    ($view:literal) => {
        concat!("select string_agg(a::text, ',' order by a) from ", $view)
    };
}

#[test]
fn a_refresh_under_another_path_reads_the_table_named_at_create() {
    check(PATH_AT_CREATE);
}

#[test]
fn a_schema_written_in_the_body_is_kept() {
    check(QUALIFIED_PUBLIC);
}

#[test]
fn a_renamed_base_is_still_read_and_its_old_name_is_not() {
    check(RENAMED_BASE);
}

#[test]
fn a_base_moved_to_another_schema_is_still_read() {
    check(MOVED_BASE);
}

#[test]
fn a_view_made_under_a_renamed_views_name_starts_afresh() {
    check(RENAMED_VIEW);
}

#[test]
fn a_view_over_a_sequence_refreshes() {
    check(SEQUENCE_BASE);
}

#[test]
fn a_view_over_a_view_sees_its_tables_writes() {
    check(VIEW_BASE);
}

#[test]
fn a_view_over_a_catalog_sees_a_new_relation() {
    check(CATALOG_BASE);
}

const PATH_AT_CREATE: &[(&str, &str)] = &[
    ("create table t (a int)", "CREATE TABLE"),
    ("insert into t values (1)", "INSERT 0 1"),
    ("create materialized view m as select a from t", "SELECT 1"),
    ("create schema s", "CREATE SCHEMA"),
    ("create table s.t (a int)", "CREATE TABLE"),
    ("insert into s.t values (100)", "INSERT 0 1"),
    ("insert into t values (2)", "INSERT 0 1"),
    ("set search_path = s, public", "SET"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    (concat_agg!("m"), "1,2"),
    ("set search_path = public", "SET"),
    ("create materialized view m2 as select a from t", "SELECT 2"),
    ("set search_path = s, public", "SET"),
    ("insert into public.t values (3)", "INSERT 0 1"),
    (
        "refresh materialized view public.m2",
        "REFRESH MATERIALIZED VIEW",
    ),
    (concat_agg!("public.m2"), "1,2,3"),
];

const QUALIFIED_PUBLIC: &[(&str, &str)] = &[
    ("create schema s", "CREATE SCHEMA"),
    ("create table s.t (a int)", "CREATE TABLE"),
    ("create table public.t (a int)", "CREATE TABLE"),
    ("insert into s.t values (7)", "INSERT 0 1"),
    ("insert into public.t values (1)", "INSERT 0 1"),
    (
        "create materialized view m as select a from public.t",
        "SELECT 1",
    ),
    (
        "select definition from pg_matviews where matviewname = 'm'",
        " SELECT a\n   FROM t;",
    ),
    ("set search_path = s, public", "SET"),
    ("insert into public.t values (2)", "INSERT 0 1"),
    (
        "refresh materialized view public.m",
        "REFRESH MATERIALIZED VIEW",
    ),
    (concat_agg!("public.m"), "1,2"),
    ("set search_path = ''", "SET"),
    (
        "select definition from pg_matviews where matviewname = 'm'",
        " SELECT a\n   FROM public.t;",
    ),
];

const RENAMED_BASE: &[(&str, &str)] = &[
    ("create table t (a int)", "CREATE TABLE"),
    ("insert into t values (1)", "INSERT 0 1"),
    ("create materialized view m as select a from t", "SELECT 1"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    ("insert into t values (2)", "INSERT 0 1"),
    ("alter table t rename to t2", "ALTER TABLE"),
    ("insert into t2 values (3)", "INSERT 0 1"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    (concat_agg!("m"), "1,2,3"),
    ("create table t (a int)", "CREATE TABLE"),
    ("insert into t values (99)", "INSERT 0 1"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    (concat_agg!("m"), "1,2,3"),
    ("insert into t2 values (4)", "INSERT 0 1"),
    ("insert into t values (98)", "INSERT 0 1"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    (concat_agg!("m"), "1,2,3,4"),
];

const MOVED_BASE: &[(&str, &str)] = &[
    ("create table t2 (a int)", "CREATE TABLE"),
    ("insert into t2 values (2), (3), (4)", "INSERT 0 3"),
    ("create schema s2", "CREATE SCHEMA"),
    (
        "create materialized view m3 as select a from t2 where a > 1",
        "SELECT 3",
    ),
    ("refresh materialized view m3", "REFRESH MATERIALIZED VIEW"),
    ("alter table t2 set schema s2", "ALTER TABLE"),
    ("insert into s2.t2 values (5)", "INSERT 0 1"),
    ("refresh materialized view m3", "REFRESH MATERIALIZED VIEW"),
    (concat_agg!("m3"), "2,3,4,5"),
    ("alter schema s2 rename to s3", "ALTER SCHEMA"),
    ("insert into s3.t2 values (6)", "INSERT 0 1"),
    ("refresh materialized view m3", "REFRESH MATERIALIZED VIEW"),
    (concat_agg!("m3"), "2,3,4,5,6"),
];

const RENAMED_VIEW: &[(&str, &str)] = &[
    ("create table t (a int)", "CREATE TABLE"),
    ("insert into t values (1)", "INSERT 0 1"),
    ("create materialized view m as select a from t", "SELECT 1"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    (
        "alter materialized view m rename to m_old",
        "ALTER MATERIALIZED VIEW",
    ),
    (
        "create materialized view m as select a + 10 as a from t",
        "SELECT 1",
    ),
    ("insert into t values (2)", "INSERT 0 1"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    (concat_agg!("m"), "11,12"),
    (
        "refresh materialized view m_old",
        "REFRESH MATERIALIZED VIEW",
    ),
    (concat_agg!("m_old"), "1,2"),
    (
        "create materialized view mm as select a from m_old",
        "SELECT 2",
    ),
    ("refresh materialized view mm", "REFRESH MATERIALIZED VIEW"),
    (
        "alter materialized view m_old rename to m_older",
        "ALTER MATERIALIZED VIEW",
    ),
    ("insert into t values (3)", "INSERT 0 1"),
    (
        "refresh materialized view m_older",
        "REFRESH MATERIALIZED VIEW",
    ),
    ("refresh materialized view mm", "REFRESH MATERIALIZED VIEW"),
    (concat_agg!("mm"), "1,2,3"),
];

const SEQUENCE_BASE: &[(&str, &str)] = &[
    ("create sequence s", "CREATE SEQUENCE"),
    ("select nextval('s')", "1"),
    (
        "create materialized view m as select last_value from s",
        "SELECT 1",
    ),
    ("select nextval('s')", "2"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    ("select last_value from m", "2"),
    ("create sequence s2", "CREATE SEQUENCE"),
    (
        "create materialized view ms as select last_value, is_called from s2",
        "SELECT 1",
    ),
    ("refresh materialized view ms", "REFRESH MATERIALIZED VIEW"),
    ("select nextval('s2')", "1"),
    ("refresh materialized view ms", "REFRESH MATERIALIZED VIEW"),
    ("select * from ms", "1|t"),
    ("select nextval('s2')", "2"),
    ("refresh materialized view ms", "REFRESH MATERIALIZED VIEW"),
    ("select * from ms", "2|t"),
];

const VIEW_BASE: &[(&str, &str)] = &[
    ("create table t (a int)", "CREATE TABLE"),
    ("insert into t values (1)", "INSERT 0 1"),
    (
        "create view v as select a from t where a > 0",
        "CREATE VIEW",
    ),
    ("create materialized view mv as select a from v", "SELECT 1"),
    ("refresh materialized view mv", "REFRESH MATERIALIZED VIEW"),
    ("insert into t values (2)", "INSERT 0 1"),
    ("refresh materialized view mv", "REFRESH MATERIALIZED VIEW"),
    (concat_agg!("mv"), "1,2"),
    (
        "create materialized view mj as select t.a from t join v on v.a = t.a",
        "SELECT 2",
    ),
    ("refresh materialized view mj", "REFRESH MATERIALIZED VIEW"),
    ("insert into t values (3)", "INSERT 0 1"),
    ("refresh materialized view mj", "REFRESH MATERIALIZED VIEW"),
    (concat_agg!("mj"), "1,2,3"),
];

const CATALOG_BASE: &[(&str, &str)] = &[
    (
        "create materialized view mc as select count(*) as n from pg_class where relname like 'zz%'",
        "SELECT 1",
    ),
    ("refresh materialized view mc", "REFRESH MATERIALIZED VIEW"),
    ("create table zz1 (a int)", "CREATE TABLE"),
    ("refresh materialized view mc", "REFRESH MATERIALIZED VIEW"),
    ("select n from mc", "1"),
];
