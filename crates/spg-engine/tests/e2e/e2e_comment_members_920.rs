//! 9.2.0 — `COMMENT ON CONSTRAINT c ON t`, `COMMENT ON CONSTRAINT c ON
//! DOMAIN d` and `COMMENT ON TRIGGER tg ON t` keep their comment, as on
//! PostgreSQL 18.6: it shows in pg_description, follows a rename, goes
//! with a drop, and a missing member or owner is refused. SPG answered
//! COMMENT to every such statement and kept nothing, so a dump's comments
//! on constraints and triggers were lost on restore. A missing schema in
//! COMMENT ON TYPE, DOMAIN or ALTER DOMAIN is now reported as the schema,
//! and a written `public.` reaches its object under an empty search path.
//! A constraint's oid is given when it is made and kept: it was its
//! position, so dropping one renumbered the rest.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn a_constraint_keeps_its_oid_when_another_goes() {
    check(OID_KEPT);
}

#[test]
fn constraint_and_trigger_comments_are_kept() {
    check(MEMBERS);
}

#[test]
fn a_missing_member_is_reported_before_the_owner() {
    check(ORDER);
}

#[test]
fn a_written_public_reaches_its_object_under_an_empty_path() {
    check(EMPTY_PATH);
    check(DOMAIN_EMPTY);
}

#[test]
fn a_missing_schema_is_reported_as_the_schema() {
    check(NOSCH);
}

const MEMBERS: &[(&str, &str)] = &[
    ("create schema sa", "CREATE SCHEMA"),
    (
        "create table t (a int constraint pos check (a > 0), b int unique)",
        "CREATE TABLE",
    ),
    (
        "create table sa.t (a int constraint pos check (a > 1))",
        "CREATE TABLE",
    ),
    (
        "create domain d as int constraint dee check (value > 0)",
        "CREATE DOMAIN",
    ),
    (
        "create function tf() returns trigger language plpgsql as $$begin return new; end$$",
        "CREATE FUNCTION",
    ),
    (
        "create trigger trig before insert on t for each row execute function tf()",
        "CREATE TRIGGER",
    ),
    ("comment on constraint pos on t is 'pub pos'", "COMMENT"),
    ("comment on constraint pos on sa.t is 'sa pos'", "COMMENT"),
    ("comment on constraint t_b_key on t is 'uniq'", "COMMENT"),
    ("comment on constraint dee on domain d is 'dom'", "COMMENT"),
    ("comment on trigger trig on t is 'tg'", "COMMENT"),
    (
        "select c.conname, c.conrelid::regclass, c.contypid::regtype, d.description from pg_description d join pg_constraint c on c.oid = d.objoid and d.classoid = 'pg_constraint'::regclass order by 1, 4",
        "dee|-|d|dom\npos|t|-|pub pos\npos|sa.t|-|sa pos\nt_b_key|t|-|uniq",
    ),
    (
        "select t.tgname, d.description from pg_description d join pg_trigger t on t.oid = d.objoid and d.classoid = 'pg_trigger'::regclass",
        "trig|tg",
    ),
    (
        "select obj_description(oid, 'pg_constraint') from pg_constraint where conname = 'pos' order by 1",
        "pub pos\nsa pos",
    ),
    (
        "comment on constraint nope on t is 'x'",
        "ERROR:  42704: constraint \"nope\" for table \"t\" does not exist",
    ),
    (
        "comment on constraint nope on domain d is 'x'",
        "ERROR:  42704: constraint \"nope\" for domain d does not exist",
    ),
    (
        "comment on constraint pos on domain d is 'x'",
        "ERROR:  42704: constraint \"pos\" for domain d does not exist",
    ),
    (
        "comment on constraint dee on t is 'x'",
        "ERROR:  42704: constraint \"dee\" for table \"t\" does not exist",
    ),
    (
        "comment on trigger nope on t is 'x'",
        "ERROR:  42704: trigger \"nope\" for table \"t\" does not exist",
    ),
    (
        "comment on constraint pos on nosuch is 'x'",
        "ERROR:  42P01: relation \"nosuch\" does not exist",
    ),
    (
        "comment on trigger trig on nosuch is 'x'",
        "ERROR:  42P01: relation \"nosuch\" does not exist",
    ),
    (
        "comment on constraint dee on domain nosuchd is 'x'",
        "ERROR:  42704: type \"nosuchd\" does not exist",
    ),
    (
        "comment on constraint pos on domain t is 'x'",
        "ERROR:  42809: \"t\" is not a domain",
    ),
    ("comment on constraint pos on t is null", "COMMENT"),
    ("comment on constraint pos on t is ''", "COMMENT"),
    (
        "select count(*) from pg_description where classoid = 'pg_constraint'::regclass",
        "3",
    ),
    (
        "alter table t rename constraint t_b_key to bk",
        "ALTER TABLE",
    ),
    ("alter trigger trig on t rename to trig2", "ALTER TRIGGER"),
    (
        "select c.conname, d.description from pg_description d join pg_constraint c on c.oid = d.objoid order by 1",
        "bk|uniq\ndee|dom\npos|sa pos",
    ),
    (
        "select t.tgname, d.description from pg_description d join pg_trigger t on t.oid = d.objoid",
        "trig2|tg",
    ),
    ("alter table t drop constraint bk", "ALTER TABLE"),
    ("drop trigger trig2 on t", "DROP TRIGGER"),
    (
        "alter table t add constraint t_b_key unique (b)",
        "ALTER TABLE",
    ),
    (
        "create trigger trig2 before insert on t for each row execute function tf()",
        "CREATE TRIGGER",
    ),
    (
        "select count(*) from pg_description where classoid in ('pg_constraint'::regclass, 'pg_trigger'::regclass)",
        "2",
    ),
    ("create role nob login", "CREATE ROLE"),
    ("grant all on schema public to nob", "GRANT"),
    ("grant all on t to nob", "GRANT"),
    ("set role nob", "SET"),
    (
        "comment on constraint pos on t is 'x'",
        "ERROR:  42501: must be owner of relation t",
    ),
    (
        "comment on trigger trig2 on t is 'x'",
        "ERROR:  42501: must be owner of relation t",
    ),
    ("reset role", "RESET"),
    ("create view v as select 1 a", "CREATE VIEW"),
    (
        "comment on constraint x on v is 'x'",
        "ERROR:  42704: constraint \"x\" for table \"v\" does not exist",
    ),
    (
        "comment on trigger x on v is 'x'",
        "ERROR:  42704: trigger \"x\" for table \"v\" does not exist",
    ),
];

const ORDER: &[(&str, &str)] = &[
    (
        "create domain d as int constraint dee check (value > 0)",
        "CREATE DOMAIN",
    ),
    ("create role nob login", "CREATE ROLE"),
    ("set role nob", "SET"),
    (
        "comment on constraint dee on domain d is 'x'",
        "ERROR:  42501: must be owner of type d",
    ),
    (
        "comment on constraint nope on domain d is 'x'",
        "ERROR:  42704: constraint \"nope\" for domain d does not exist",
    ),
    ("reset role", "RESET"),
    (
        "create table \"T\" (a int constraint \"Pos\" check (a > 0))",
        "CREATE TABLE",
    ),
    ("comment on constraint \"Pos\" on \"T\" is 'q'", "COMMENT"),
    (
        "comment on constraint pos on \"T\" is 'q'",
        "ERROR:  42704: constraint \"pos\" for table \"T\" does not exist",
    ),
    (
        "select obj_description(oid, 'pg_constraint') from pg_constraint where conname = 'Pos'",
        "q",
    ),
];

const NOSCH: &[(&str, &str)] = &[
    (
        "comment on type nosch.d is 'x'",
        "ERROR:  3F000: schema \"nosch\" does not exist",
    ),
    (
        "comment on domain nosch.d is 'x'",
        "ERROR:  3F000: schema \"nosch\" does not exist",
    ),
    (
        "comment on function nosch.f() is 'x'",
        "ERROR:  3F000: schema \"nosch\" does not exist",
    ),
    (
        "drop domain nosch.d",
        "ERROR:  3F000: schema \"nosch\" does not exist",
    ),
    (
        "alter domain nosch.d add check (value > 0)",
        "ERROR:  3F000: schema \"nosch\" does not exist",
    ),
    (
        "comment on materialized view nosch.mv is 'x'",
        "ERROR:  3F000: schema \"nosch\" does not exist",
    ),
    (
        "comment on constraint c on nosch.t is 'x'",
        "ERROR:  3F000: schema \"nosch\" does not exist",
    ),
    (
        "comment on trigger c on nosch.t is 'x'",
        "ERROR:  3F000: schema \"nosch\" does not exist",
    ),
    (
        "comment on constraint c on domain nosch.d is 'x'",
        "ERROR:  3F000: schema \"nosch\" does not exist",
    ),
];

const EMPTY_PATH: &[(&str, &str)] = &[
    ("create domain d as int", "CREATE DOMAIN"),
    ("create type en as enum ('a')", "CREATE TYPE"),
    (
        "create function f() returns int language sql as 'select 1'",
        "CREATE FUNCTION",
    ),
    (
        "create aggregate ag(int) (sfunc = int4pl, stype = int)",
        "CREATE AGGREGATE",
    ),
    (
        "create collation co (provider = icu, locale = 'und')",
        "CREATE COLLATION",
    ),
    (
        "create conversion cv for 'LATIN1' to 'UTF8' from iso8859_1_to_utf8",
        "CREATE CONVERSION",
    ),
    (
        "create text search configuration tc (copy = simple)",
        "CREATE TEXT SEARCH CONFIGURATION",
    ),
    ("create table t (a int)", "CREATE TABLE"),
    ("create view v as select 1 a", "CREATE VIEW"),
    ("create sequence s", "CREATE SEQUENCE"),
    ("create index i on t (a)", "CREATE INDEX"),
    ("create materialized view mv as select 1 a", "SELECT 1"),
    ("select pg_catalog.set_config('search_path', '', false)", ""),
    ("comment on domain public.d is 'x'", "COMMENT"),
    ("comment on type public.en is 'x'", "COMMENT"),
    ("comment on function public.f() is 'x'", "COMMENT"),
    ("comment on aggregate public.ag(int) is 'x'", "COMMENT"),
    ("comment on collation public.co is 'x'", "COMMENT"),
    ("comment on conversion public.cv is 'x'", "COMMENT"),
    (
        "comment on text search configuration public.tc is 'x'",
        "COMMENT",
    ),
    ("comment on table public.t is 'x'", "COMMENT"),
    ("comment on column public.t.a is 'x'", "COMMENT"),
    ("comment on view public.v is 'x'", "COMMENT"),
    ("comment on sequence public.s is 'x'", "COMMENT"),
    ("comment on index public.i is 'x'", "COMMENT"),
    ("comment on materialized view public.mv is 'x'", "COMMENT"),
    (
        "select count(*) from pg_catalog.pg_description where description = 'x'",
        "13",
    ),
];

const DOMAIN_EMPTY: &[(&str, &str)] = &[
    (
        "create domain d as int constraint dee check (value > 0)",
        "CREATE DOMAIN",
    ),
    (
        "create table t (a int constraint pos check (a > 0))",
        "CREATE TABLE",
    ),
    ("select pg_catalog.set_config('search_path', '', false)", ""),
    ("comment on domain public.d is 'dd'", "COMMENT"),
    (
        "comment on constraint dee on domain public.d is 'x'",
        "COMMENT",
    ),
    ("comment on constraint pos on public.t is 'y'", "COMMENT"),
    ("comment on type public.d is 'dd'", "COMMENT"),
    (
        "alter domain public.d add constraint e check (value < 9)",
        "ALTER DOMAIN",
    ),
    (
        "select obj_description(oid, 'pg_catalog.pg_constraint') from pg_catalog.pg_constraint where conname in ('dee', 'pos') order by 1",
        "\n",
    ),
];

const OID_KEPT: &[(&str, &str)] = &[
    ("CREATE TABLE p (id int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE t (a int CONSTRAINT ck1 CHECK (a > 0), b int CONSTRAINT u1 UNIQUE, c int CONSTRAINT fk1 REFERENCES p, d int CONSTRAINT ck2 CHECK (d < 9))",
        "CREATE TABLE",
    ),
    (
        "CREATE TEMP TABLE before AS SELECT conname, oid FROM pg_constraint WHERE conrelid = 't'::regclass",
        "SELECT 4",
    ),
    ("ALTER TABLE t DROP CONSTRAINT ck1", "ALTER TABLE"),
    (
        "SELECT b.conname, b.oid = c.oid AS same FROM before b JOIN pg_constraint c ON c.conname = b.conname AND c.conrelid = 't'::regclass ORDER BY 1",
        "ck2|t\nfk1|t\nu1|t",
    ),
    (
        "ALTER TABLE t ADD CONSTRAINT ck3 CHECK (a < 100)",
        "ALTER TABLE",
    ),
    (
        "SELECT count(DISTINCT oid) = count(*) FROM pg_constraint",
        "t",
    ),
    (
        "SELECT count(*) FROM pg_constraint c JOIN before b ON b.oid = c.oid AND b.conname <> c.conname",
        "0",
    ),
    (
        "SELECT obj_description(oid, 'pg_constraint') FROM pg_constraint WHERE conname = 'ck2'",
        "",
    ),
    ("COMMENT ON CONSTRAINT ck2 ON t IS 'two'", "COMMENT"),
    ("ALTER TABLE t DROP CONSTRAINT u1", "ALTER TABLE"),
    (
        "SELECT obj_description(oid, 'pg_constraint') FROM pg_constraint WHERE conname = 'ck2'",
        "two",
    ),
    ("ALTER TABLE t RENAME CONSTRAINT ck2 TO ck2x", "ALTER TABLE"),
    (
        "SELECT obj_description(oid, 'pg_constraint') FROM pg_constraint WHERE conname = 'ck2x'",
        "two",
    ),
    (
        "CREATE DOMAIN dm AS int CONSTRAINT d1 CHECK (VALUE > 0) CONSTRAINT d2 CHECK (VALUE < 9)",
        "CREATE DOMAIN",
    ),
    ("COMMENT ON CONSTRAINT d2 ON DOMAIN dm IS 'dee'", "COMMENT"),
    ("ALTER DOMAIN dm DROP CONSTRAINT d1", "ALTER DOMAIN"),
    (
        "SELECT obj_description(oid, 'pg_constraint') FROM pg_constraint WHERE conname = 'd2'",
        "dee",
    ),
    (
        "SELECT count(DISTINCT oid) = count(*) FROM pg_constraint",
        "t",
    ),
    (
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
        "CREATE FUNCTION",
    ),
    (
        "CREATE TRIGGER tg1 BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    (
        "CREATE TRIGGER tg2 BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE TRIGGER",
    ),
    ("COMMENT ON TRIGGER tg2 ON t IS 'trig'", "COMMENT"),
    ("DROP TRIGGER tg1 ON t", "DROP TRIGGER"),
    (
        "ALTER TABLE t ADD CONSTRAINT ck4 CHECK (a > -5)",
        "ALTER TABLE",
    ),
    (
        "SELECT obj_description(oid, 'pg_trigger') FROM pg_trigger WHERE tgname = 'tg2'",
        "trig",
    ),
];
