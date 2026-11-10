//! 9.2.0 — a DROP naming a relation of another kind is refused before
//! anything is dropped, `IF EXISTS` or not, with the statement that removes
//! it as the hint, and the messages about a relation or a function name it
//! bare, in the datadir's own database and in one made by CREATE DATABASE.
//! SPG said the relation did not exist, `DROP TABLE mv` dropped a
//! materialized view, a trigger's refusal named `s.t3` (`x1.s.t3`), and a
//! grant's warning quoted a function's key, whose separator cut the
//! message short on the wire. Answers are PostgreSQL 18.6's.

use spg_engine::Engine;

use crate::harness_920::check;

const SETUP: &[(&str, &str)] = &[
    ("create table t (a int)", "CREATE TABLE"),
    ("create table t2 (a int)", "CREATE TABLE"),
    ("create view v as select 1 as x", "CREATE VIEW"),
    ("create materialized view mv as select 1 as x", "SELECT 1"),
    ("create sequence sq", "CREATE SEQUENCE"),
    ("create index ti on t (a)", "CREATE INDEX"),
    ("create schema s", "CREATE SCHEMA"),
    ("create view s.sv as select 1 as x", "CREATE VIEW"),
    ("create table s.t3 (a int)", "CREATE TABLE"),
];

const CASES: &[(&str, &str)] = &[
    (
        "drop table v",
        "ERROR:  42809: \"v\" is not a table\nHINT:  Use DROP VIEW to remove a view.",
    ),
    (
        "drop table if exists v",
        "ERROR:  42809: \"v\" is not a table\nHINT:  Use DROP VIEW to remove a view.",
    ),
    (
        "drop table t2, v",
        "ERROR:  42809: \"v\" is not a table\nHINT:  Use DROP VIEW to remove a view.",
    ),
    ("select count(*) from pg_class where relname = 't2'", "1"),
    (
        "drop table s.sv",
        "ERROR:  42809: \"sv\" is not a table\nHINT:  Use DROP VIEW to remove a view.",
    ),
    (
        "drop view t",
        "ERROR:  42809: \"t\" is not a view\nHINT:  Use DROP TABLE to remove a table.",
    ),
    (
        "drop view if exists t",
        "ERROR:  42809: \"t\" is not a view\nHINT:  Use DROP TABLE to remove a table.",
    ),
    (
        "drop view mv",
        "ERROR:  42809: \"mv\" is not a view\nHINT:  Use DROP MATERIALIZED VIEW to remove a materialized view.",
    ),
    (
        "drop materialized view v",
        "ERROR:  42809: \"v\" is not a materialized view\nHINT:  Use DROP VIEW to remove a view.",
    ),
    (
        "drop table mv",
        "ERROR:  42809: \"mv\" is not a table\nHINT:  Use DROP MATERIALIZED VIEW to remove a materialized view.",
    ),
    ("select count(*) from pg_class where relname = 'mv'", "1"),
    (
        "drop table sq",
        "ERROR:  42809: \"sq\" is not a table\nHINT:  Use DROP SEQUENCE to remove a sequence.",
    ),
    (
        "drop sequence t",
        "ERROR:  42809: \"t\" is not a sequence\nHINT:  Use DROP TABLE to remove a table.",
    ),
    (
        "drop index t",
        "ERROR:  42809: \"t\" is not an index\nHINT:  Use DROP TABLE to remove a table.",
    ),
    (
        "drop table ti",
        "ERROR:  42809: \"ti\" is not a table\nHINT:  Use DROP INDEX to remove an index.",
    ),
    (
        "drop view ti",
        "ERROR:  42809: \"ti\" is not a view\nHINT:  Use DROP INDEX to remove an index.",
    ),
    (
        "create trigger tx instead of insert on s.t3 for each row execute function nosuch()",
        "ERROR:  42809: \"t3\" is a table\nDETAIL:  Tables cannot have INSTEAD OF triggers.",
    ),
    (
        "create trigger tv before insert on s.sv for each row execute function nosuch()",
        "ERROR:  42809: \"sv\" is a view\nDETAIL:  Views cannot have row-level BEFORE or AFTER triggers.",
    ),
    ("drop table t2", "DROP TABLE"),
    ("drop view v", "DROP VIEW"),
    ("drop index ti", "DROP INDEX"),
];

fn in_both_databases(cases: &[(&str, &str)]) {
    let own: Vec<(&str, &str)> = SETUP.iter().chain(cases).copied().collect();
    check(&own);
    let created: Vec<(&str, &str)> = [
        ("create database x1", "CREATE DATABASE"),
        ("set spg.database = 'x1'", "SET"),
    ]
    .iter()
    .chain(&own)
    .copied()
    .collect();
    check(&created);
}

#[test]
fn a_drop_of_another_kind_is_refused_by_kind() {
    in_both_databases(CASES);
}

#[test]
fn a_grant_that_gives_nothing_names_the_object_bare() {
    for database in ["postgres", "x1"] {
        let mut e = Engine::new();
        e.execute("create database x1").unwrap();
        e.execute(&format!("set spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "create role gw_ro",
            "create role gw_rx",
            "create schema s",
            "grant usage on schema s to gw_ro",
            "create table t2 (a int)",
            "create table s.t3 (a int)",
            "create function f2() returns int language sql as 'select 1'",
            "create function s.f3() returns int language sql as 'select 1'",
            "grant select on t2, s.t3 to gw_ro",
            "set role gw_ro",
        ] {
            e.execute(sql)
                .unwrap_or_else(|err| panic!("{database}: {sql}: {err:?}"));
        }
        for (sql, want) in [
            (
                "grant select on t2 to gw_rx",
                "no privileges were granted for \"t2\"",
            ),
            (
                "grant select on s.t3 to gw_rx",
                "no privileges were granted for \"t3\"",
            ),
            (
                "grant execute on function f2() to gw_rx",
                "no privileges were granted for \"f2\"",
            ),
            (
                "grant execute on function s.f3() to gw_rx",
                "no privileges were granted for \"f3\"",
            ),
        ] {
            e.execute(sql)
                .unwrap_or_else(|err| panic!("{database}: {sql}: {err:?}"));
            let got: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
            assert_eq!(got, [want], "{database}: {sql}");
        }
    }
}
