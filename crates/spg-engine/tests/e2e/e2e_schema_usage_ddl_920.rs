//! 9.2.0 — a name written `s.x` in a utility statement is looked up
//! through `s` only with USAGE on `s`, as on PostgreSQL 18.6: before the
//! object is found or its owner asked, under IF EXISTS, and for an object
//! the role owns. SPG let such a role reach the object and answered
//! "must be owner", "does not exist", or carried the statement out.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn a_written_schema_needs_usage() {
    check(WRITTEN_SCHEMAS);
}

#[test]
fn maintenance_triggers_and_grants_need_it_too() {
    check(MORE_STATEMENTS);
}

// a schema the role may not use is off its path, and a bare name there is
// missing; TRUNCATE named an empty schema in its refusal
#[test]
fn a_bare_name_off_the_path_is_missing() {
    check(BARE_NAMES);
}

const WRITTEN_SCHEMAS: &[(&str, &str)] = &[
    ("create schema sa", "CREATE SCHEMA"),
    ("create table sa.t (a int)", "CREATE TABLE"),
    ("create domain sa.d as int", "CREATE DOMAIN"),
    ("create type sa.en as enum ('a')", "CREATE TYPE"),
    ("create sequence sa.s", "CREATE SEQUENCE"),
    ("create view sa.v as select 1 as x", "CREATE VIEW"),
    ("create index sa_i on sa.t (a)", "CREATE INDEX"),
    (
        "create function sa.f() returns int language sql as 'select 1'",
        "CREATE FUNCTION",
    ),
    ("create role nob login", "CREATE ROLE"),
    ("create table sa.own (a int)", "CREATE TABLE"),
    ("alter table sa.own owner to nob", "ALTER TABLE"),
    ("create domain sa.ownd as int", "CREATE DOMAIN"),
    ("alter domain sa.ownd owner to nob", "ALTER DOMAIN"),
    ("grant select on sa.t to nob", "GRANT"),
    ("set role nob", "SET"),
    (
        "drop table sa.t",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop table if exists sa.t",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop table sa.nothere",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop table if exists sa.nothere",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop table nosuch.t",
        "ERROR:  3F000: schema \"nosuch\" does not exist",
    ),
    ("drop table if exists nosuch.t", "DROP TABLE"),
    (
        "alter table sa.t add column b int",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "alter table if exists sa.t add column b int",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "alter table sa.t rename to t2",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "alter table sa.own add column b int",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "alter table sa.own rename to own2",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "alter table sa.own owner to nob",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop table sa.own",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "truncate sa.t",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "truncate sa.own",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "lock table sa.t",
        "ERROR:  25P01: LOCK TABLE can only be used in transaction blocks",
    ),
    (
        "create index on sa.own (a)",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop index sa.sa_i",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop view sa.v",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop sequence sa.s",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "alter sequence sa.s restart",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop function sa.f()",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "alter function sa.f() rename to g",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop type sa.en",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "alter type sa.en add value 'b'",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop domain sa.d",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "alter domain sa.d set default 1",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop domain sa.ownd",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "alter domain sa.ownd set default 1",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "comment on table sa.t is 'x'",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "comment on table sa.own is 'x'",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "comment on column sa.t.a is 'x'",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "comment on type sa.en is 'x'",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "comment on domain sa.ownd is 'x'",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "comment on function sa.f() is 'x'",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "grant select on sa.t to public",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "grant select on sa.own to public",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "grant usage on sequence sa.s to public",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "grant execute on function sa.f() to public",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "grant usage on type sa.en to public",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "grant select on all tables in schema sa to public",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "revoke select on sa.own from public",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "select nextval('sa.s')",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "select 'a'::sa.en",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "select sa.f()",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "create table pub_t (c sa.d)",
        "ERROR:  42501: permission denied for schema public",
    ),
    (
        "create table pub_t2 (c sa.ownd)",
        "ERROR:  42501: permission denied for schema public",
    ),
    ("reset role", "RESET"),
    ("set search_path = sa, public", "SET"),
    ("set role nob", "SET"),
    (
        "select * from t",
        "ERROR:  42P01: relation \"t\" does not exist",
    ),
    ("drop table t", "ERROR:  42P01: table \"t\" does not exist"),
    (
        "drop table own",
        "ERROR:  42P01: table \"own\" does not exist",
    ),
    (
        "alter table own add column c int",
        "ERROR:  42P01: relation \"own\" does not exist",
    ),
    (
        "comment on table own is 'y'",
        "ERROR:  42P01: relation \"own\" does not exist",
    ),
];

const MORE_STATEMENTS: &[(&str, &str)] = &[
    ("create schema sa", "CREATE SCHEMA"),
    ("create table sa.t (a int)", "CREATE TABLE"),
    (
        "create materialized view sa.mv as select 1 as x",
        "SELECT 1",
    ),
    (
        "create function public.tf() returns trigger language plpgsql as 'begin return new; end'",
        "CREATE FUNCTION",
    ),
    (
        "create trigger tr before insert on sa.t for each row execute function public.tf()",
        "CREATE TRIGGER",
    ),
    ("create index sa_i on sa.t (a)", "CREATE INDEX"),
    ("create role nob login", "CREATE ROLE"),
    ("set role nob", "SET"),
    (
        "vacuum sa.t",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "analyze sa.t",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "refresh materialized view sa.mv",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "create trigger tr2 before insert on sa.t for each row execute function public.tf()",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop trigger tr on sa.t",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop trigger if exists tr on sa.t",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "create policy p on sa.t",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "reindex table sa.t",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "cluster sa.t using sa_i",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "comment on schema sa is 'x'",
        "ERROR:  42501: must be owner of schema sa",
    ),
    (
        "comment on trigger tr on sa.t is 'x'",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "comment on constraint nope on sa.t is 'x'",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "alter table sa.t set schema public",
        "ERROR:  42501: permission denied for schema sa",
    ),
    (
        "drop schema sa",
        "ERROR:  42501: must be owner of schema sa",
    ),
    (
        "alter schema sa rename to sb",
        "ERROR:  42501: must be owner of schema sa",
    ),
    (
        "grant usage on schema sa to public",
        "ERROR:  42501: permission denied for schema sa",
    ),
    ("begin", "BEGIN"),
    (
        "lock table sa.t",
        "ERROR:  42501: permission denied for schema sa",
    ),
    ("rollback", "ROLLBACK"),
];

const BARE_NAMES: &[(&str, &str)] = &[
    ("create table t (a int)", "CREATE TABLE"),
    ("create role nob login", "CREATE ROLE"),
    ("revoke usage on schema public from public", "REVOKE"),
    ("set role nob", "SET"),
    ("vacuum t", "ERROR:  42P01: relation \"t\" does not exist"),
    ("analyze t", "ERROR:  42P01: relation \"t\" does not exist"),
    ("drop table t", "ERROR:  42P01: table \"t\" does not exist"),
    ("drop table if exists t", "DROP TABLE"),
    (
        "comment on table t is 'x'",
        "ERROR:  42P01: relation \"t\" does not exist",
    ),
    ("truncate t", "ERROR:  42P01: relation \"t\" does not exist"),
    (
        "lock table t",
        "ERROR:  25P01: LOCK TABLE can only be used in transaction blocks",
    ),
    ("reset role", "RESET"),
    ("grant usage on schema public to public", "GRANT"),
];
