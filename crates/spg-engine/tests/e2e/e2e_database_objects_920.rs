//! 9.2.0 — each database has schemas, functions, aggregates and types of
//! its own, as on PostgreSQL 18.6: another database can make one of the
//! same name, a call or a cast reaches this database's, the catalogs list
//! this database's, and dropping or renaming a schema, or dropping or
//! renaming a database, touches that database's objects alone. They were
//! shared, so `CREATE SCHEMA sa` in a second database said it existed,
//! and `DROP SCHEMA sa CASCADE` there dropped the first database's
//! tables, sequences, functions and types with it. Extensions, operators,
//! event triggers, publications and default privileges were shared too:
//! a default grant made in one database applied in every other, and an
//! event trigger fired in all of them. A trigger on a table
//! outside the datadir's own database never fired, and a statement that
//! ran a part of itself on its own read the rest in the datadir's own
//! database and the default search path.

use crate::e2e_before_row_triggers_920::check;

// another database's views and rules are not in this one's pg_rewrite,
// where pg_dump checked each against pg_class and stopped
#[test]
fn a_database_s_rewrite_rules_are_its_own() {
    check(REWRITE);
}

const REWRITE: &[(&str, &str)] = &[
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create table t2 (a int)", "CREATE TABLE"),
    ("create view v2 as select a from t2", "CREATE VIEW"),
    (
        "create materialized view m2 as select a from t2",
        "SELECT 0",
    ),
    (
        "create rule r2 as on insert to t2 do instead nothing",
        "CREATE RULE",
    ),
    // the system views' and pg_settings' rules are in every database's, the user's in its own
    (
        "select count(*) from pg_rewrite where ev_class <> 'pg_settings'::regclass and oid >= 16384",
        "3",
    ),
    ("set spg.database = 'postgres'", "SET"),
    (
        "select count(*) from pg_rewrite where ev_class <> 'pg_settings'::regclass and oid >= 16384",
        "0",
    ),
];

#[test]
fn each_database_has_its_own_schemas_functions_and_types() {
    check(SCHEMAS);
}

#[test]
fn a_database_s_objects_are_its_own_through_drop_and_rename() {
    check(OBJECTS);
}

// a trigger's reads, a rule, a query that runs a part on its own and a
// constraint's number all keep to the session's database and search path
#[test]
fn a_session_s_database_holds_inside_one_statement() {
    check(SESSIONS);
}

// a type named in another database is not reached from this one, and
// its labels, fields and rows are not listed here
#[test]
fn another_database_s_types_are_out_of_reach() {
    check(TYPES);
}

// a trigger whose body reads a system view through a part run on its
// own leaves the statement in the session's database
#[test]
fn a_trigger_s_reads_keep_the_session_s_database() {
    check(TRIGGER_READS);
}

// extensions, operators, event triggers, publications and default
// privileges belong to the database they were made in
#[test]
fn objects_kept_by_name_belong_to_their_database() {
    check(BY_NAME);
}

const SCHEMAS: &[(&str, &str)] = &[
    ("create schema sa", "CREATE SCHEMA"),
    ("create table sa.t (a int)", "CREATE TABLE"),
    (
        "create function sa.f() returns int language sql as 'select 1'",
        "CREATE FUNCTION",
    ),
    ("create type sa.e as enum ('x')", "CREATE TYPE"),
    ("create domain sa.d as int", "CREATE DOMAIN"),
    ("create sequence sa.s", "CREATE SEQUENCE"),
    (
        "create function public.pf() returns int language sql as 'select 2'",
        "CREATE FUNCTION",
    ),
    ("create type public.pe as enum ('y')", "CREATE TYPE"),
    ("create sequence public.ps", "CREATE SEQUENCE"),
    ("comment on schema sa is 'in postgres'", "COMMENT"),
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    (
        "select nspname from pg_namespace where nspname in ('sa', 'sb') order by 1",
        "",
    ),
    (
        "select proname from pg_proc where proname in ('f', 'pf') order by 1",
        "",
    ),
    (
        "select typname from pg_type where typname in ('e', 'pe', 'd') order by 1",
        "",
    ),
    (
        "select relname from pg_class where relname in ('t', 's', 'ps') order by 1",
        "",
    ),
    ("create schema sa", "CREATE SCHEMA"),
    ("create schema sb", "CREATE SCHEMA"),
    (
        "create function sa.f() returns int language sql as 'select 10'",
        "CREATE FUNCTION",
    ),
    ("select sa.f()", "10"),
    ("create type public.pe as enum ('z')", "CREATE TYPE"),
    ("create sequence public.ps", "CREATE SEQUENCE"),
    ("select nextval('public.ps')", "1"),
    ("comment on schema sa is 'in r'", "COMMENT"),
    (
        "select obj_description(oid, 'pg_namespace') from pg_namespace where nspname = 'sa'",
        "in r",
    ),
    ("alter schema sb rename to sc", "ALTER SCHEMA"),
    ("drop schema sa cascade", "DROP SCHEMA"),
    ("set spg.database = 'postgres'", "SET"),
    (
        "select nspname from pg_namespace where nspname in ('sa', 'sb', 'sc') order by 1",
        "sa",
    ),
    (
        "select obj_description(oid, 'pg_namespace') from pg_namespace where nspname = 'sa'",
        "in postgres",
    ),
    ("select sa.f()", "1"),
    ("select count(*) from sa.t", "0"),
    ("select nextval('public.ps')", "1"),
    ("select enum_range(null::public.pe)", "{y}"),
];
const OBJECTS: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create schema sa", "CREATE SCHEMA"),
    (
        "create domain sa.pos as int check (value > 0)",
        "CREATE DOMAIN",
    ),
    ("create type sa.mood as enum ('sad', 'ok')", "CREATE TYPE"),
    (
        "create function sa.dbl(int) returns int language sql as 'select $1 * 2'",
        "CREATE FUNCTION",
    ),
    (
        "create aggregate sa.mysum(int) (sfunc = int4pl, stype = int, initcond = '0')",
        "CREATE AGGREGATE",
    ),
    ("create table sa.t (a sa.pos, m sa.mood)", "CREATE TABLE"),
    ("insert into sa.t values (1, 'ok')", "INSERT 0 1"),
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create schema sa", "CREATE SCHEMA"),
    (
        "create domain sa.pos as int check (value > 10)",
        "CREATE DOMAIN",
    ),
    ("create type sa.mood as enum ('happy')", "CREATE TYPE"),
    (
        "create function sa.dbl(int) returns int language sql as 'select $1 * 3'",
        "CREATE FUNCTION",
    ),
    (
        "create aggregate sa.mysum(int) (sfunc = int4pl, stype = int, initcond = '100')",
        "CREATE AGGREGATE",
    ),
    ("create table sa.t (a sa.pos, m sa.mood)", "CREATE TABLE"),
    ("insert into sa.t values (11, 'happy')", "INSERT 0 1"),
    (
        "insert into sa.t values (5, 'happy')",
        "ERROR:  value for domain sa.pos violates check constraint \"pos_check\"",
    ),
    (
        "insert into sa.t values (11, 'ok')",
        "ERROR:  invalid input value for enum sa.mood: \"ok\"",
    ),
    (
        "create view sa.v as select sa.dbl(a) as d, m from sa.t",
        "CREATE VIEW",
    ),
    ("select * from sa.v", "33|happy"),
    ("select sa.mysum(a) from sa.t", "111"),
    (
        "create function sa.tg() returns trigger language plpgsql as $$ begin new.a := new.a + 1; return new; end $$",
        "CREATE FUNCTION",
    ),
    (
        "create trigger t_tg before insert on sa.t for each row execute function sa.tg()",
        "CREATE TRIGGER",
    ),
    ("insert into sa.t values (20, 'happy')", "INSERT 0 1"),
    ("select a from sa.t order by a", "11\n21"),
    ("alter function sa.dbl(int) rename to tpl", "ALTER FUNCTION"),
    ("select sa.tpl(2)", "6"),
    ("grant usage on schema sa to ro", "GRANT"),
    ("grant execute on function sa.tpl(int) to ro", "GRANT"),
    ("comment on function sa.tpl(int) is 'r fn'", "COMMENT"),
    ("comment on type sa.mood is 'r mood'", "COMMENT"),
    (
        "select n.nspname, has_schema_privilege('ro', n.oid, 'usage') from pg_namespace n where nspname = 'sa'",
        "sa|t",
    ),
    (
        "select count(*) from pg_proc where proname in ('dbl', 'tpl', 'mysum', 'tg')",
        "3",
    ),
    (
        "select typname from pg_type where typname in ('pos', 'mood') order by 1",
        "mood\npos",
    ),
    ("alter schema sa rename to sb", "ALTER SCHEMA"),
    ("select sb.tpl(1)", "3"),
    ("set spg.database = 'postgres'", "SET"),
    (
        "select n.nspname, has_schema_privilege('ro', n.oid, 'usage') from pg_namespace n where nspname in ('sa', 'sb') order by 1",
        "sa|f",
    ),
    ("select sa.dbl(2), (select sa.mysum(a) from sa.t)", "4|1"),
    ("select a, m from sa.t", "1|ok"),
    ("insert into sa.t values (5, 'sad')", "INSERT 0 1"),
    (
        "select obj_description('sa.dbl(int)'::regprocedure, 'pg_proc'), obj_description('sa.mood'::regtype, 'pg_type')",
        "|",
    ),
    (
        "select proname from pg_proc where proname in ('dbl', 'tpl', 'mysum', 'tg') order by 1",
        "dbl\nmysum",
    ),
    ("alter database r rename to r2", "ALTER DATABASE"),
    ("set spg.database = 'r2'", "SET"),
    ("select sb.tpl(4)", "12"),
    ("select count(*) from sb.t", "2"),
    ("set spg.database = 'postgres'", "SET"),
    ("drop database r2", "DROP DATABASE"),
    (
        "select nspname from pg_namespace where nspname in ('sa', 'sb') order by 1",
        "sa",
    ),
    ("select sa.dbl(5)", "10"),
    ("select count(*) from sa.t", "2"),
    ("create database r2", "CREATE DATABASE"),
    ("set spg.database = 'r2'", "SET"),
    (
        "select nspname from pg_namespace where nspname in ('sa', 'sb') order by 1",
        "",
    ),
    (
        "select count(*) from pg_proc where proname in ('dbl', 'tpl', 'mysum', 'tg')",
        "0",
    ),
    (
        "select count(*) from pg_type where typname in ('pos', 'mood')",
        "0",
    ),
];

const SESSIONS: &[(&str, &str)] = &[
    ("create schema sa", "CREATE SCHEMA"),
    (
        "create domain sa.pos as int check (value > 0)",
        "CREATE DOMAIN",
    ),
    ("create table t2 (a int)", "CREATE TABLE"),
    ("insert into t2 values (1)", "INSERT 0 1"),
    ("create view vv as select 1 as x", "CREATE VIEW"),
    ("set search_path = sa, public", "SET"),
    (
        "select format_type(t.oid, null), array(select x from unnest(array[2,1]) x order by x) from pg_catalog.pg_type t where t.typname = 'pos'",
        "pos|{1,2}",
    ),
    ("reset search_path", "RESET"),
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create schema sa", "CREATE SCHEMA"),
    (
        "create domain sa.pos as int check (value > 10)",
        "CREATE DOMAIN",
    ),
    ("create table t2 (a int)", "CREATE TABLE"),
    ("insert into t2 values (1), (2), (3)", "INSERT 0 3"),
    ("create table t (a int, b int)", "CREATE TABLE"),
    (
        "create function tg() returns trigger language plpgsql as $$ declare n int; begin select count(*) into n from t2; new.b := n; return new; end $$",
        "CREATE FUNCTION",
    ),
    (
        "create trigger t_tg before insert on t for each row execute function tg()",
        "CREATE TRIGGER",
    ),
    ("insert into t (a) values (1)", "INSERT 0 1"),
    ("select a, b from t", "1|3"),
    ("create table log (a int)", "CREATE TABLE"),
    (
        "create rule r_log as on insert to t do also insert into log values (new.a)",
        "CREATE RULE",
    ),
    ("insert into t (a) values (2)", "INSERT 0 1"),
    ("select a from log", "2"),
    ("create view vr as select 2 as y", "CREATE VIEW"),
    (
        "select relname from pg_class where relname in ('vv', 'vr') order by 1",
        "vr",
    ),
    (
        "select format_type(t.oid, null), array(select x from unnest(array[2,1]) x order by x) from pg_catalog.pg_type t where t.typname = 'pos'",
        "sa.pos|{1,2}",
    ),
    ("set spg.database = 'postgres'", "SET"),
    (
        "select relname from pg_class where relname in ('vv', 'vr') order by 1",
        "vv",
    ),
    ("create table x (a int)", "CREATE TABLE"),
    ("set spg.database = 'r'", "SET"),
    (
        "select pg_get_constraintdef(c.oid) from pg_constraint c join pg_type t on t.oid = c.contypid where t.typname = 'pos'",
        "CHECK ((VALUE > 10))",
    ),
    ("set spg.database = 'postgres'", "SET"),
    ("alter database r rename to r2", "ALTER DATABASE"),
    ("set spg.database = 'r2'", "SET"),
    (
        "select nspname from pg_namespace where nspname = 'sa'",
        "sa",
    ),
    ("create schema sa", "ERROR:  schema \"sa\" already exists"),
    (
        "select pg_get_constraintdef(c.oid) from pg_constraint c join pg_type t on t.oid = c.contypid where t.typname = 'pos'",
        "CHECK ((VALUE > 10))",
    ),
];

const TYPES: &[(&str, &str)] = &[
    ("create schema sa", "CREATE SCHEMA"),
    ("create type sa.mood as enum ('sad', 'ok')", "CREATE TYPE"),
    ("create type sa.pair as (x int, y text)", "CREATE TYPE"),
    (
        "create domain sa.pos as int check (value > 0)",
        "CREATE DOMAIN",
    ),
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("select count(*) from pg_enum", "0"),
    (
        "select count(*) from pg_type where typname in ('mood', 'pair', 'pos')",
        "0",
    ),
    (
        "select count(*) from pg_attribute a join pg_class c on c.oid = a.attrelid where c.relname = 'pair'",
        "0",
    ),
    (
        "select 'ok'::sa.mood",
        "ERROR:  schema \"sa\" does not exist",
    ),
    (
        "select '(1,x)'::sa.pair",
        "ERROR:  schema \"sa\" does not exist",
    ),
    ("select 5::sa.pos", "ERROR:  schema \"sa\" does not exist"),
    (
        "create table tt (m sa.mood)",
        "ERROR:  schema \"sa\" does not exist",
    ),
    ("create schema sa", "CREATE SCHEMA"),
    (
        "create table tt (m sa.mood)",
        "ERROR:  type \"sa.mood\" does not exist",
    ),
    ("create type sa.mood as enum ('happy')", "CREATE TYPE"),
    ("select count(*) from pg_enum", "1"),
    ("select enum_range(null::sa.mood)", "{happy}"),
    ("create table tt (m sa.mood)", "CREATE TABLE"),
    ("insert into tt values ('happy')", "INSERT 0 1"),
    (
        "insert into tt values ('ok')",
        "ERROR:  invalid input value for enum sa.mood: \"ok\"",
    ),
];

const TRIGGER_READS: &[(&str, &str)] = &[
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create view vr as select 1 as y", "CREATE VIEW"),
    ("create table t (a int, b int)", "CREATE TABLE"),
    (
        "create function tg() returns trigger language plpgsql as $$ declare n int; begin select count(*) into n from pg_catalog.pg_class c where c.relname = 'vr' and array(select x from unnest(array[2, 1]) x order by x) is not null; new.b := n; return new; end $$",
        "CREATE FUNCTION",
    ),
    (
        "create trigger t_tg before insert on t for each row execute function tg()",
        "CREATE TRIGGER",
    ),
    ("insert into t (a) values (1)", "INSERT 0 1"),
    ("select a, b from t", "1|1"),
];

const BY_NAME: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create extension hstore", "CREATE EXTENSION"),
    (
        "create function f_eq(int, text) returns bool language sql as 'select $1::text = $2'",
        "CREATE FUNCTION",
    ),
    (
        "create operator === (leftarg = int, rightarg = text, function = f_eq)",
        "CREATE OPERATOR",
    ),
    ("create type tcast as (a int)", "CREATE TYPE"),
    (
        "create function tc(int) returns tcast language sql as 'select row($1)::tcast'",
        "CREATE FUNCTION",
    ),
    (
        "create cast (int as tcast) with function tc(int)",
        "CREATE CAST",
    ),
    (
        "create function evf() returns event_trigger language plpgsql as $$ begin raise notice 'ddl in postgres'; end $$",
        "CREATE FUNCTION",
    ),
    (
        "create event trigger evt on ddl_command_start execute function evf()",
        "CREATE EVENT TRIGGER",
    ),
    ("create table pt (a int)", "CREATE TABLE"),
    ("create publication pub for table pt", "CREATE PUBLICATION"),
    (
        "alter default privileges grant select on tables to ro",
        "ALTER DEFAULT PRIVILEGES",
    ),
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    (
        "select extname from pg_extension where extname = 'hstore'",
        "",
    ),
    ("create extension hstore", "CREATE EXTENSION"),
    ("drop extension hstore", "DROP EXTENSION"),
    ("set spg.database = 'postgres'", "SET"),
    ("select count(*) from pg_type where typname = 'hstore'", "1"),
    ("set spg.database = 'r'", "SET"),
    ("create extension hstore", "CREATE EXTENSION"),
    (
        "select count(*) from pg_operator where oprname = '==='",
        "0",
    ),
    (
        "select 1 === '1'",
        "ERROR:  operator does not exist: integer === unknown\nHINT:  No operator matches the given name and argument types. You might need to add explicit type casts.",
    ),
    (
        "select count(*) from pg_cast c join pg_type t on t.oid = c.casttarget where t.typname = 'tcast'",
        "0",
    ),
    ("select evtname from pg_event_trigger", ""),
    ("create table x (a int)", "CREATE TABLE"),
    ("select pubname from pg_publication", ""),
    ("create publication pub", "CREATE PUBLICATION"),
    ("select count(*) from pg_default_acl", "0"),
    ("create table y (a int)", "CREATE TABLE"),
    ("select has_table_privilege('ro', 'y', 'select')", "f"),
    ("set spg.database = 'postgres'", "SET"),
    ("select pubname from pg_publication order by 1", "pub"),
    (
        "select extname from pg_extension where extname = 'hstore'",
        "hstore",
    ),
    (
        "alter default privileges grant select on tables to ro",
        "ALTER DEFAULT PRIVILEGES",
    ),
    ("set spg.database = 'r'", "SET"),
    ("select count(*) from pg_default_acl", "0"),
    (
        "drop event trigger evt",
        "ERROR:  event trigger \"evt\" does not exist",
    ),
    ("set spg.database = 'postgres'", "SET"),
    ("select evtname from pg_event_trigger", "evt"),
    ("alter database r rename to r2", "ALTER DATABASE"),
    ("set spg.database = 'r2'", "SET"),
    (
        "select extname from pg_extension where extname = 'hstore'",
        "hstore",
    ),
    ("select pubname from pg_publication order by 1", "pub"),
    ("select count(*) from pg_default_acl", "0"),
    (
        "select count(*) from pg_operator where oprname = '==='",
        "0",
    ),
    ("set spg.database = 'postgres'", "SET"),
    ("drop database r2", "DROP DATABASE"),
    ("create database r2", "CREATE DATABASE"),
    ("set spg.database = 'r2'", "SET"),
    (
        "select extname from pg_extension where extname = 'hstore'",
        "",
    ),
    ("select pubname from pg_publication order by 1", ""),
    ("select count(*) from pg_default_acl", "0"),
];
