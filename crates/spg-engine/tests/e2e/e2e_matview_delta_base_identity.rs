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
    ("set search_path = s, public", "SET"),
    ("insert into t values (9)", "INSERT 0 1"),
    ("refresh materialized view m2", "REFRESH MATERIALIZED VIEW"),
    (
        "select string_agg(a::text, ',' order by a) from m2",
        "1,2,3,9",
    ),
];
