//! 9.2.0 — REVOKE takes back what its grantor granted, and what was
//! granted on it, as on PostgreSQL 18.6, where the login role is the
//! bootstrap superuser; here the login role is `admin`, which owns what
//! the cases make. An entry is one grantee's privileges from one grantor:
//! SPG merged a grantee's entries, so a REVOKE by the owner took what
//! another role had granted. Taking a privilege takes its grant option,
//! and what the grantee granted on an option it no longer holds is a
//! dependent privilege: the REVOKE is refused (`dependent privileges
//! exist`) or, under CASCADE, takes it too. SPG left it: after `REVOKE …
//! FROM ra CASCADE` a role ra had granted to could still read the table.
//! `DROP OWNED` takes what the owner granted the role, the same way.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn a_revoke_takes_its_grantors_entry_and_what_hangs_on_it() {
    check(CHAINS);
}

#[test]
fn every_kind_of_object_refuses_or_cascades() {
    check(KINDS);
}

#[test]
fn drop_owned_takes_what_the_owner_granted() {
    check(DROP_OWNED);
}

const CHAINS: &[(&str, &str)] = &[
    ("create role ra login", "CREATE ROLE"),
    ("create role rb login", "CREATE ROLE"),
    ("create role rc login", "CREATE ROLE"),
    ("create table t (a int, b int)", "CREATE TABLE"),
    ("grant select, insert on t to ra with grant option", "GRANT"),
    ("set role ra", "SET"),
    ("grant select on t to rb with grant option", "GRANT"),
    ("grant insert on t to rc", "GRANT"),
    ("set role rb", "SET"),
    ("grant select on t to rc", "GRANT"),
    ("reset role", "RESET"),
    (
        "select relacl from pg_class where relname = 't'",
        "{admin=arwdDxtm/admin,ra=a*r*/admin,rb=r*/ra,rc=a/ra,rc=r/rb}",
    ),
    ("revoke select on t from rb", "REVOKE"),
    (
        "select relacl from pg_class where relname = 't'",
        "{admin=arwdDxtm/admin,ra=a*r*/admin,rb=r*/ra,rc=a/ra,rc=r/rb}",
    ),
    (
        "revoke select on t from ra",
        "ERROR:  dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
    ),
    (
        "select relacl from pg_class where relname = 't'",
        "{admin=arwdDxtm/admin,ra=a*r*/admin,rb=r*/ra,rc=a/ra,rc=r/rb}",
    ),
    (
        "revoke grant option for select on t from ra",
        "ERROR:  dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
    ),
    (
        "select relacl from pg_class where relname = 't'",
        "{admin=arwdDxtm/admin,ra=a*r*/admin,rb=r*/ra,rc=a/ra,rc=r/rb}",
    ),
    (
        "revoke grant option for select on t from ra cascade",
        "REVOKE",
    ),
    (
        "select relacl from pg_class where relname = 't'",
        "{admin=arwdDxtm/admin,ra=a*r/admin,rc=a/ra}",
    ),
    ("set role ra", "SET"),
    ("revoke insert on t from rc", "REVOKE"),
    (
        "select relacl from pg_class where relname = 't'",
        "{admin=arwdDxtm/admin,ra=a*r/admin}",
    ),
    ("reset role", "RESET"),
    ("revoke all on t from ra cascade", "REVOKE"),
    (
        "select relacl from pg_class where relname = 't'",
        "{admin=arwdDxtm/admin}",
    ),
    ("grant select on t to rb", "GRANT"),
    ("set role rb", "SET"),
    ("revoke select on t from rb", "REVOKE"),
    ("reset role", "RESET"),
    (
        "select relacl from pg_class where relname = 't'",
        "{admin=arwdDxtm/admin,rb=r/admin}",
    ),
    ("grant select (a) on t to ra with grant option", "GRANT"),
    ("set role ra", "SET"),
    ("grant select (a) on t to rb", "GRANT"),
    ("reset role", "RESET"),
    (
        "select attname, attacl from pg_attribute where attrelid = 't'::regclass and attnum > 0 order by attnum",
        "a|{ra=r*/admin,rb=r/ra}\nb|",
    ),
    (
        "revoke select (a) on t from ra",
        "ERROR:  dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
    ),
    ("revoke select (a) on t from ra cascade", "REVOKE"),
    (
        "select attname, attacl from pg_attribute where attrelid = 't'::regclass and attnum > 0 order by attnum",
        "a|\nb|",
    ),
    ("create schema s", "CREATE SCHEMA"),
    ("grant usage on schema s to ra with grant option", "GRANT"),
    ("set role ra", "SET"),
    ("grant usage on schema s to rb", "GRANT"),
    ("reset role", "RESET"),
    (
        "revoke usage on schema s from ra",
        "ERROR:  dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
    ),
    ("revoke usage on schema s from ra cascade", "REVOKE"),
    (
        "select nspacl from pg_namespace where nspname = 's'",
        "{admin=UC/admin}",
    ),
    (
        "create function f() returns int language sql as 'select 1'",
        "CREATE FUNCTION",
    ),
    (
        "grant execute on function f() to ra with grant option",
        "GRANT",
    ),
    ("set role ra", "SET"),
    ("grant execute on function f() to rb", "GRANT"),
    ("reset role", "RESET"),
    ("revoke execute on function f() from rb", "REVOKE"),
    (
        "select proacl from pg_proc where proname = 'f'",
        "{=X/admin,admin=X/admin,ra=X*/admin,rb=X/ra}",
    ),
    (
        "revoke execute on function f() from ra",
        "ERROR:  dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
    ),
    ("revoke execute on function f() from ra cascade", "REVOKE"),
    (
        "select proacl from pg_proc where proname = 'f'",
        "{=X/admin,admin=X/admin}",
    ),
    ("drop table t", "DROP TABLE"),
    ("drop schema s", "DROP SCHEMA"),
    ("drop function f", "DROP FUNCTION"),
    ("drop role ra, rb, rc", "DROP ROLE"),
];

const KINDS: &[(&str, &str)] = &[
    ("create role ra login", "CREATE ROLE"),
    ("create role rb login", "CREATE ROLE"),
    ("create sequence sq", "CREATE SEQUENCE"),
    ("create type e as enum ('a')", "CREATE TYPE"),
    ("create table t (a int)", "CREATE TABLE"),
    ("create view v as select a from t", "CREATE VIEW"),
    (
        "create aggregate ag(int) (sfunc = int4pl, stype = int)",
        "CREATE AGGREGATE",
    ),
    (
        "grant usage on sequence sq to ra with grant option",
        "GRANT",
    ),
    ("grant usage on type e to ra with grant option", "GRANT"),
    ("grant select on v to ra with grant option", "GRANT"),
    ("grant select (a) on v to ra with grant option", "GRANT"),
    (
        "grant execute on function ag(int) to ra with grant option",
        "GRANT",
    ),
    (
        "grant execute on function lower(text) to ra with grant option",
        "GRANT",
    ),
    (
        "grant usage on language sql to ra with grant option",
        "GRANT",
    ),
    (
        "grant connect on database postgres to ra with grant option",
        "GRANT",
    ),
    ("set role ra", "SET"),
    ("grant usage on sequence sq to rb", "GRANT"),
    ("grant usage on type e to rb", "GRANT"),
    ("grant select on v to rb", "GRANT"),
    ("grant select (a) on v to rb", "GRANT"),
    ("grant execute on function ag(int) to rb", "GRANT"),
    ("grant execute on function lower(text) to rb", "GRANT"),
    ("grant usage on language sql to rb", "GRANT"),
    ("grant connect on database postgres to rb", "GRANT"),
    ("reset role", "RESET"),
    (
        "revoke usage on sequence sq from ra",
        "ERROR:  dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
    ),
    (
        "revoke usage on type e from ra restrict",
        "ERROR:  dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
    ),
    (
        "revoke select on v from ra",
        "ERROR:  dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
    ),
    (
        "revoke select (a) on v from ra",
        "ERROR:  dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
    ),
    (
        "revoke execute on function ag(int) from ra",
        "ERROR:  dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
    ),
    (
        "revoke execute on function lower(text) from ra",
        "ERROR:  dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
    ),
    (
        "revoke usage on language sql from ra",
        "ERROR:  dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
    ),
    (
        "revoke connect on database postgres from ra",
        "ERROR:  dependent privileges exist\nHINT:  Use CASCADE to revoke them too.",
    ),
    ("revoke usage on sequence sq from ra cascade", "REVOKE"),
    ("revoke usage on type e from ra cascade", "REVOKE"),
    ("revoke select on v from ra cascade", "REVOKE"),
    ("revoke select (a) on v from ra cascade", "REVOKE"),
    (
        "revoke execute on function ag(int) from ra cascade",
        "REVOKE",
    ),
    (
        "revoke execute on function lower(text) from ra cascade",
        "REVOKE",
    ),
    ("revoke usage on language sql from ra cascade", "REVOKE"),
    (
        "revoke connect on database postgres from ra cascade",
        "REVOKE",
    ),
    (
        "select relacl from pg_class where relname in ('sq', 'v') order by relname",
        "{admin=rwU/admin}\n{admin=arwdDxtm/admin}",
    ),
    (
        "select attacl from pg_attribute where attrelid = 'v'::regclass and attname = 'a'",
        "",
    ),
    (
        "select typacl from pg_type where typname = 'e'",
        "{=U/admin,admin=U/admin}",
    ),
    (
        "select proacl from pg_proc where proname in ('ag', 'lower') and pronamespace <> 0 order by oid",
        "{=X/postgres,postgres=X/postgres}\n\n\n{=X/admin,admin=X/admin}",
    ),
    (
        "select lanacl from pg_language where lanname = 'sql'",
        "{=U/postgres,postgres=U/postgres}",
    ),
    (
        "select datacl from pg_database where datname = 'postgres'",
        "{=Tc/postgres,postgres=CTc/postgres}",
    ),
    ("grant select on t to ra with grant option", "GRANT"),
    ("set role ra", "SET"),
    ("grant select on t to rb with grant option", "GRANT"),
    ("set role rb", "SET"),
    ("grant select on t to ra", "GRANT"),
    ("reset role", "RESET"),
    (
        "select relacl from pg_class where relname = 't'",
        "{admin=arwdDxtm/admin,ra=r*/admin,rb=r*/ra,ra=r/rb}",
    ),
    ("revoke select on t from ra cascade", "REVOKE"),
    (
        "select relacl from pg_class where relname = 't'",
        "{admin=arwdDxtm/admin}",
    ),
    (
        "alter default privileges grant select on tables to ra with grant option",
        "ALTER DEFAULT PRIVILEGES",
    ),
    (
        "alter default privileges revoke select on tables from ra cascade",
        "ALTER DEFAULT PRIVILEGES",
    ),
    (
        "alter default privileges revoke select on tables from ra restrict",
        "ALTER DEFAULT PRIVILEGES",
    ),
    ("select count(*) from pg_default_acl", "0"),
    ("drop owned by rb", "DROP OWNED"),
    ("drop owned by ra", "DROP OWNED"),
    ("drop view v", "DROP VIEW"),
    ("drop table t", "DROP TABLE"),
    ("drop sequence sq", "DROP SEQUENCE"),
    ("drop type e", "DROP TYPE"),
    ("drop aggregate ag(int)", "DROP AGGREGATE"),
    ("drop role ra, rb", "DROP ROLE"),
];

const DROP_OWNED: &[(&str, &str)] = &[
    ("create role ra login", "CREATE ROLE"),
    ("create role rb login", "CREATE ROLE"),
    ("create role rc login", "CREATE ROLE"),
    ("create table t (a int)", "CREATE TABLE"),
    ("grant select on t to ra with grant option", "GRANT"),
    ("grant insert on t to rb with grant option", "GRANT"),
    ("set role ra", "SET"),
    ("grant select on t to rb with grant option", "GRANT"),
    ("set role rb", "SET"),
    ("grant select on t to rc", "GRANT"),
    ("grant insert on t to rc", "GRANT"),
    ("reset role", "RESET"),
    (
        "select relacl from pg_class where relname = 't'",
        "{admin=arwdDxtm/admin,ra=r*/admin,rb=a*/admin,rb=r*/ra,rc=ar/rb}",
    ),
    ("drop owned by rb", "DROP OWNED"),
    (
        "select relacl from pg_class where relname = 't'",
        "{admin=arwdDxtm/admin,ra=r*/admin,rb=r*/ra,rc=r/rb}",
    ),
    (
        "drop role rb",
        "ERROR:  role \"rb\" cannot be dropped because some objects depend on it\nDETAIL:  privileges for table t",
    ),
    ("drop owned by ra", "DROP OWNED"),
    (
        "select relacl from pg_class where relname = 't'",
        "{admin=arwdDxtm/admin}",
    ),
    ("drop role rb", "DROP ROLE"),
    ("drop owned by rc", "DROP OWNED"),
    ("drop table t", "DROP TABLE"),
    ("drop role ra, rb, rc", "ERROR:  role \"rb\" does not exist"),
];
