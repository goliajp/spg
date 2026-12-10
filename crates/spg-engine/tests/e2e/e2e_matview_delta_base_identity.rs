//! A materialized view kept up to date between refreshes follows the
//! table its body reads, not every table that shares that table's name:
//! a same-named table in another database or another schema leaves the
//! view alone, and writes to the view's own table reach it. Answers are
//! PostgreSQL 18.6's.

use crate::harness_920::check;

#[test]
fn a_view_in_another_database_follows_its_own_table() {
    check(DATABASES);
}

#[test]
fn a_view_on_a_schema_qualified_table_follows_that_table() {
    check(SCHEMAS);
}

#[test]
fn a_quoted_name_is_a_different_table() {
    check(QUOTED);
}

#[test]
fn a_quoted_base_qualifies_its_columns_by_its_own_spelling() {
    check(QUOTED_QUALIFIER);
}

#[test]
fn a_refresh_under_another_search_path_reads_the_views_own_table() {
    check(OTHER_PATH);
}

#[test]
fn a_refresh_under_another_search_path_keeps_counting_the_views_table() {
    check(PATH_THEN_WRITE);
}

const DATABASES: &[(&str, &str)] = &[
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create table t (a int)", "CREATE TABLE"),
    ("insert into t values (1)", "INSERT 0 1"),
    ("create materialized view m as select a from t", "SELECT 1"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    ("set spg.database = 'postgres'", "SET"),
    ("create table t (a int)", "CREATE TABLE"),
    ("insert into t values (100)", "INSERT 0 1"),
    ("set spg.database = 'r'", "SET"),
    ("insert into t values (2)", "INSERT 0 1"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from m", "1,2"),
    ("insert into t values (3)", "INSERT 0 1"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from m", "1,2,3"),
    ("set spg.database = 'postgres'", "SET"),
    ("insert into t values (101)", "INSERT 0 1"),
    ("set spg.database = 'r'", "SET"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from m", "1,2,3"),
];

const SCHEMAS: &[(&str, &str)] = &[
    ("create table t (a int)", "CREATE TABLE"),
    ("insert into t values (100), (101)", "INSERT 0 2"),
    ("create schema s", "CREATE SCHEMA"),
    ("create table s.t (a int)", "CREATE TABLE"),
    ("insert into s.t values (1)", "INSERT 0 1"),
    (
        "create materialized view m2 as select a from s.t",
        "SELECT 1",
    ),
    ("refresh materialized view m2", "REFRESH MATERIALIZED VIEW"),
    ("insert into t values (102)", "INSERT 0 1"),
    ("insert into s.t values (2)", "INSERT 0 1"),
    ("refresh materialized view m2", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from m2", "1,2"),
    ("insert into t values (103)", "INSERT 0 1"),
    ("refresh materialized view m2", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from m2", "1,2"),
    ("create materialized view m3 as select a from t", "SELECT 4"),
    ("refresh materialized view m3", "REFRESH MATERIALIZED VIEW"),
    ("insert into s.t values (3)", "INSERT 0 1"),
    ("insert into t values (104)", "INSERT 0 1"),
    ("refresh materialized view m3", "REFRESH MATERIALIZED VIEW"),
    (
        "select string_agg(a::text, ',' order by a) from m3",
        "100,101,102,103,104",
    ),
    ("refresh materialized view m2", "REFRESH MATERIALIZED VIEW"),
    (
        "select string_agg(a::text, ',' order by a) from m2",
        "1,2,3",
    ),
    ("set search_path = s, public", "SET"),
    ("insert into t values (9)", "INSERT 0 1"),
    ("refresh materialized view m2", "REFRESH MATERIALIZED VIEW"),
    (
        "select string_agg(a::text, ',' order by a) from m2",
        "1,2,3,9",
    ),
    ("create materialized view m4 as select a from t", "SELECT 4"),
    ("refresh materialized view m4", "REFRESH MATERIALIZED VIEW"),
    ("insert into t values (10)", "INSERT 0 1"),
    ("refresh materialized view m4", "REFRESH MATERIALIZED VIEW"),
    (
        "select string_agg(a::text, ',' order by a) from m4",
        "1,2,3,9,10",
    ),
];

const QUOTED: &[(&str, &str)] = &[
    ("create table t (a int)", "CREATE TABLE"),
    ("create table \"T\" (a int)", "CREATE TABLE"),
    ("insert into t values (1)", "INSERT 0 1"),
    ("create materialized view m as select a from t", "SELECT 1"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    ("insert into \"T\" values (5)", "INSERT 0 1"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from m", "1"),
    (
        "create materialized view mq as select a from \"T\"",
        "SELECT 1",
    ),
    ("refresh materialized view mq", "REFRESH MATERIALIZED VIEW"),
    ("insert into \"T\" values (6)", "INSERT 0 1"),
    ("insert into t values (7)", "INSERT 0 1"),
    ("refresh materialized view mq", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from mq", "5,6"),
    ("refresh materialized view m", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from m", "1,7"),
];

const OTHER_PATH: &[(&str, &str)] = &[
    ("create schema s2", "CREATE SCHEMA"),
    ("create table t2 (a int)", "CREATE TABLE"),
    ("create table s2.t2 (x text, a int)", "CREATE TABLE"),
    ("insert into t2 values (1)", "INSERT 0 1"),
    ("insert into s2.t2 values ('z', 50)", "INSERT 0 1"),
    (
        "create materialized view m2 as select a from t2",
        "SELECT 1",
    ),
    ("refresh materialized view m2", "REFRESH MATERIALIZED VIEW"),
    ("insert into t2 values (2)", "INSERT 0 1"),
    ("set search_path = s2, public", "SET"),
    ("refresh materialized view m2", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from m2", "1,2"),
];

const PATH_THEN_WRITE: &[(&str, &str)] = &[
    ("create schema s3", "CREATE SCHEMA"),
    ("create table t3 (a int)", "CREATE TABLE"),
    ("create table s3.t3 (a int)", "CREATE TABLE"),
    ("insert into t3 values (1)", "INSERT 0 1"),
    (
        "create materialized view m5 as select a from t3",
        "SELECT 1",
    ),
    ("refresh materialized view m5", "REFRESH MATERIALIZED VIEW"),
    ("insert into t3 values (2)", "INSERT 0 1"),
    ("set search_path = s3, public", "SET"),
    ("refresh materialized view m5", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from m5", "1,2"),
    ("insert into public.t3 values (3)", "INSERT 0 1"),
    ("refresh materialized view m5", "REFRESH MATERIALIZED VIEW"),
    (
        "select string_agg(a::text, ',' order by a) from m5",
        "1,2,3",
    ),
    ("set search_path = public", "SET"),
    ("insert into t3 values (4)", "INSERT 0 1"),
    ("refresh materialized view m5", "REFRESH MATERIALIZED VIEW"),
    (
        "select string_agg(a::text, ',' order by a) from m5",
        "1,2,3,4",
    ),
];

const QUOTED_QUALIFIER: &[(&str, &str)] = &[
    ("create table \"Q\" (a int)", "CREATE TABLE"),
    ("insert into \"Q\" values (1)", "INSERT 0 1"),
    (
        "create materialized view mq as select \"Q\".a from \"Q\" where \"Q\".a > 0",
        "SELECT 1",
    ),
    ("refresh materialized view mq", "REFRESH MATERIALIZED VIEW"),
    ("insert into \"Q\" values (2)", "INSERT 0 1"),
    ("refresh materialized view mq", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from mq", "1,2"),
];
