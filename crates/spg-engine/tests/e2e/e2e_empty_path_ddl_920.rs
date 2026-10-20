//! 9.2.0 — DDL under an empty search path, as a pg_dump script restores
//! and as an application hardened against path tricks runs: a written
//! `public.x` reaches its object and only that, as on PostgreSQL 18.6,
//! and a bare name the path does not reach finds nothing. DROP TABLE of
//! a table a view or a foreign key depends on went through, and a bare
//! DROP TYPE dropped public's type.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn a_dependent_still_holds_back_a_drop() {
    check(DEPENDENTS);
}

#[test]
fn columns_functions_and_parents_are_held_back_too() {
    check(MORE_DEPENDENTS);
    check(ON_THE_PATH);
}

#[test]
fn a_rename_and_a_cascade_reach_the_written_object() {
    check(RENAMES);
}

#[test]
fn a_cast_reaches_the_type_it_names() {
    check(CASTS);
    check(CASTS_IN_A_SCHEMA);
}

#[test]
fn types_are_reached_only_as_written() {
    check(TYPES);
}

const DEPENDENTS: &[(&str, &str)] = &[
    ("create table p (id int primary key)", "CREATE TABLE"),
    ("create table c (pid int references p)", "CREATE TABLE"),
    ("create table u (a int)", "CREATE TABLE"),
    ("create view w as select a from u", "CREATE VIEW"),
    ("create sequence sq", "CREATE SEQUENCE"),
    (
        "create table s (a int default nextval('sq'))",
        "CREATE TABLE",
    ),
    ("create type ct as (x int)", "CREATE TYPE"),
    ("create table ctu (a ct)", "CREATE TABLE"),
    ("select pg_catalog.set_config('search_path', '', false)", ""),
    (
        "drop table public.p",
        "ERROR:  2BP01: cannot drop table public.p because other objects depend on it\nDETAIL:  constraint c_pid_fkey on table public.c depends on table public.p\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    (
        "truncate public.p",
        "ERROR:  0A000: cannot truncate a table referenced in a foreign key constraint\nDETAIL:  Table \"c\" references \"p\".\nHINT:  Truncate table \"c\" at the same time, or use TRUNCATE ... CASCADE.",
    ),
    (
        "drop table public.u",
        "ERROR:  2BP01: cannot drop table public.u because other objects depend on it\nDETAIL:  view public.w depends on table public.u\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("drop view public.w", "DROP VIEW"),
    (
        "drop sequence public.sq",
        "ERROR:  2BP01: cannot drop sequence public.sq because other objects depend on it\nDETAIL:  default value for column a of table public.s depends on sequence public.sq\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    (
        "drop type public.ct",
        "ERROR:  2BP01: cannot drop type public.ct because other objects depend on it\nDETAIL:  column a of table public.ctu depends on type public.ct\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("alter table public.u rename to u2", "ALTER TABLE"),
    (
        "select count(*) from public.w",
        "ERROR:  42P01: relation \"public.w\" does not exist",
    ),
    ("alter table public.u2 rename to u", "ALTER TABLE"),
    (
        "drop table public.u, public.w",
        "ERROR:  42P01: table \"w\" does not exist",
    ),
];

const TYPES: &[(&str, &str)] = &[
    ("create domain d as int", "CREATE DOMAIN"),
    ("create type en as enum ('a')", "CREATE TYPE"),
    (
        "create aggregate ag(int) (sfunc = int4pl, stype = int)",
        "CREATE AGGREGATE",
    ),
    ("create table t (a d)", "CREATE TABLE"),
    ("create role nob", "CREATE ROLE"),
    ("select pg_catalog.set_config('search_path', '', false)", ""),
    ("grant usage on type public.en to nob", "GRANT"),
    ("grant usage on domain public.d to nob", "GRANT"),
    ("revoke usage on type public.en from nob", "REVOKE"),
    (
        "grant usage on type public.nosuch to nob",
        "ERROR:  42704: type \"public.nosuch\" does not exist",
    ),
    (
        "grant usage on type en to nob",
        "ERROR:  42704: type \"en\" does not exist",
    ),
    (
        "grant usage on domain public.en to nob",
        "ERROR:  42809: \"public.en\" is not a domain",
    ),
    ("select public.ag(a) from (values (1), (2)) v(a)", "3"),
    ("select public.ag(1)", "1"),
    (
        "alter domain d owner to postgres",
        "ERROR:  42704: type \"d\" does not exist",
    ),
    (
        "alter domain d add constraint c check (value > 0)",
        "ERROR:  42704: type \"d\" does not exist",
    ),
    (
        "alter domain d drop default",
        "ERROR:  42704: type \"d\" does not exist",
    ),
    ("alter domain public.d owner to postgres", "ALTER DOMAIN"),
    (
        "alter type en owner to postgres",
        "ERROR:  42704: type \"en\" does not exist",
    ),
    (
        "alter type en add value 'b'",
        "ERROR:  42704: type \"en\" does not exist",
    ),
    ("drop domain d", "ERROR:  42704: type \"d\" does not exist"),
    ("drop type en", "ERROR:  42704: type \"en\" does not exist"),
    (
        "alter table public.t alter column a type int",
        "ALTER TABLE",
    ),
    ("drop domain public.d", "DROP DOMAIN"),
    ("create table public.u (a int)", "CREATE TABLE"),
    (
        "create view public.w as select a from public.u",
        "CREATE VIEW",
    ),
    (
        "drop table public.u",
        "ERROR:  2BP01: cannot drop table public.u because other objects depend on it\nDETAIL:  view public.w depends on table public.u\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("drop table public.u cascade", "DROP TABLE"),
];

const MORE_DEPENDENTS: &[(&str, &str)] = &[
    (
        "create table pt (a int) partition by range (a)",
        "CREATE TABLE",
    ),
    (
        "create table pt1 partition of pt for values from (0) to (10)",
        "CREATE TABLE",
    ),
    ("create table u (a int, b int)", "CREATE TABLE"),
    ("create view w as select a from u", "CREATE VIEW"),
    ("create view w2 as select a from w", "CREATE VIEW"),
    ("create materialized view mv as select a from u", "SELECT 0"),
    (
        "create function f() returns int language sql as 'select 1'",
        "CREATE FUNCTION",
    ),
    ("create view fv as select f() x", "CREATE VIEW"),
    ("create table ih (a int)", "CREATE TABLE"),
    ("create table ic () inherits (ih)", "CREATE TABLE"),
    ("select pg_catalog.set_config('search_path', '', false)", ""),
    (
        "drop view public.w",
        "ERROR:  2BP01: cannot drop view public.w because other objects depend on it\nDETAIL:  view public.w2 depends on view public.w\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    (
        "alter table public.u drop column a",
        "ERROR:  2BP01: cannot drop column a of table public.u because other objects depend on it\nDETAIL:  view public.w depends on column a of table public.u\nview public.w2 depends on view public.w\nmaterialized view public.mv depends on column a of table public.u\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("alter table public.u drop column b", "ALTER TABLE"),
    (
        "alter table public.u alter column a type text",
        "ERROR:  0A000: cannot alter type of a column used by a view or rule\nDETAIL:  rule _RETURN on view public.w depends on column \"a\"",
    ),
    (
        "drop function public.f()",
        "ERROR:  2BP01: cannot drop function public.f() because other objects depend on it\nDETAIL:  view public.fv depends on function public.f()\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    (
        "drop table public.ih",
        "ERROR:  2BP01: cannot drop table public.ih because other objects depend on it\nDETAIL:  table public.ic depends on table public.ih\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("drop table public.pt", "DROP TABLE"),
    (
        "select count(*) from pg_catalog.pg_class where relname in ('pt', 'pt1')",
        "0",
    ),
    ("drop view public.w cascade", "DROP VIEW"),
    ("drop materialized view public.mv", "DROP MATERIALIZED VIEW"),
    ("drop table public.u", "DROP TABLE"),
];

const ON_THE_PATH: &[(&str, &str)] = &[
    (
        "create table pt (a int) partition by range (a)",
        "CREATE TABLE",
    ),
    (
        "create table pt1 partition of pt for values from (0) to (10)",
        "CREATE TABLE",
    ),
    ("create table u (a int, b int)", "CREATE TABLE"),
    ("create view w as select a from u", "CREATE VIEW"),
    ("create view w2 as select a from w", "CREATE VIEW"),
    ("create materialized view mv as select a from u", "SELECT 0"),
    (
        "create function f() returns int language sql as 'select 1'",
        "CREATE FUNCTION",
    ),
    ("create view fv as select f() x", "CREATE VIEW"),
    ("create table ih (a int)", "CREATE TABLE"),
    ("create table ic () inherits (ih)", "CREATE TABLE"),
    (
        "drop view w",
        "ERROR:  2BP01: cannot drop view w because other objects depend on it\nDETAIL:  view w2 depends on view w\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    (
        "alter table u drop column a",
        "ERROR:  2BP01: cannot drop column a of table u because other objects depend on it\nDETAIL:  view w depends on column a of table u\nview w2 depends on view w\nmaterialized view mv depends on column a of table u\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("alter table u drop column b", "ALTER TABLE"),
    (
        "alter table u alter column a type text",
        "ERROR:  0A000: cannot alter type of a column used by a view or rule\nDETAIL:  rule _RETURN on view w depends on column \"a\"",
    ),
    (
        "drop function f()",
        "ERROR:  2BP01: cannot drop function f() because other objects depend on it\nDETAIL:  view fv depends on function f()\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    (
        "drop table ih",
        "ERROR:  2BP01: cannot drop table ih because other objects depend on it\nDETAIL:  table ic depends on table ih\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
    ),
    ("drop table pt", "DROP TABLE"),
    (
        "select count(*) from pg_catalog.pg_class where relname in ('pt', 'pt1')",
        "0",
    ),
    ("drop view w cascade", "DROP VIEW"),
    ("drop materialized view mv", "DROP MATERIALIZED VIEW"),
    ("drop table u", "DROP TABLE"),
];

const RENAMES: &[(&str, &str)] = &[
    ("create type en as enum ('a')", "CREATE TYPE"),
    ("create table p (id int primary key)", "CREATE TABLE"),
    ("create table c (pid int references p)", "CREATE TABLE"),
    ("create table p2 (id int primary key)", "CREATE TABLE"),
    ("create table c2 (pid int references p2)", "CREATE TABLE"),
    ("select pg_catalog.set_config('search_path', '', false)", ""),
    (
        "alter type en rename to en2",
        "ERROR:  42704: type \"en\" does not exist",
    ),
    (
        "alter type en rename value 'a' to 'z'",
        "ERROR:  42704: type \"en\" does not exist",
    ),
    ("alter type public.en rename value 'a' to 'z'", "ALTER TYPE"),
    ("alter type public.en rename to en2", "ALTER TYPE"),
    (
        "select pg_catalog.array_to_string(pg_catalog.enum_range(null::public.en2), ',')",
        "z",
    ),
    ("drop table public.p cascade", "DROP TABLE"),
    ("insert into public.c values (5)", "INSERT 0 1"),
    ("select count(*) from public.c", "1"),
    ("drop table public.p2, public.c2", "DROP TABLE"),
    (
        "select count(*) from pg_catalog.pg_class where relname in ('p2', 'c2')",
        "0",
    ),
];

const CASTS: &[(&str, &str)] = &[
    ("create type en as enum ('a', 'b')", "CREATE TYPE"),
    ("create table p (id int primary key)", "CREATE TABLE"),
    ("create table c (pid int references p)", "CREATE TABLE"),
    ("select enum_range(null::en)", "{a,b}"),
    ("select enum_range(null::public.en)", "{a,b}"),
    ("select pg_catalog.set_config('search_path', '', false)", ""),
    ("select pg_catalog.enum_range(null::public.en)", "{a,b}"),
    ("select pg_catalog.enum_first(null::public.en)", "a"),
    ("select 'b'::public.en", "b"),
    ("reset search_path", "RESET"),
    ("drop table p cascade", "DROP TABLE"),
];

const CASTS_IN_A_SCHEMA: &[(&str, &str)] = &[
    ("create schema sa", "CREATE SCHEMA"),
    ("create type sa.en as enum ('x', 'y')", "CREATE TYPE"),
    ("set search_path = sa", "SET"),
    ("select enum_range(null::en)", "{x,y}"),
    ("select enum_first(null::sa.en)", "x"),
    (
        "create domain sa.pos as int check (value > 0)",
        "CREATE DOMAIN",
    ),
    ("reset search_path", "RESET"),
    ("create domain pd as int check (value > 0)", "CREATE DOMAIN"),
];
