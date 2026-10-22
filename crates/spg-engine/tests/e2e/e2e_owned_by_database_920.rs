//! 9.2.0 — `DROP OWNED` and `REASSIGN OWNED` in one database leave a
//! same-named object of another database alone, as on PostgreSQL 18.6:
//! dropping a role's table `t` in `r` dropped `q`'s own `t`. Privileges
//! another database's objects grant, and the owner's own entries there,
//! are kept; `DROP ROLE` names a table bare when its schema is on the
//! search path.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn drop_owned_leaves_another_database_s_namesakes() {
    check(SAME_NAMES);
}

#[test]
fn reassign_owned_keeps_another_database_s_privileges() {
    check(OTHER_ACLS);
}

const SAME_NAMES: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create database r", "CREATE DATABASE"),
    ("create database q", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create table t (a int)", "CREATE TABLE"),
    ("alter table t owner to ro", "ALTER TABLE"),
    ("create sequence sq", "CREATE SEQUENCE"),
    ("alter sequence sq owner to ro", "ALTER SEQUENCE"),
    (
        "create function f() returns int language sql as 'select 1'",
        "CREATE FUNCTION",
    ),
    ("alter function f() owner to ro", "ALTER FUNCTION"),
    (
        "create aggregate ag(int) (sfunc = int4pl, stype = int)",
        "CREATE AGGREGATE",
    ),
    ("alter aggregate ag(int) owner to ro", "ALTER AGGREGATE"),
    ("set spg.database = 'q'", "SET"),
    ("create table t (a int)", "CREATE TABLE"),
    ("create sequence sq", "CREATE SEQUENCE"),
    (
        "create function f() returns int language sql as 'select 2'",
        "CREATE FUNCTION",
    ),
    (
        "create aggregate ag(int) (sfunc = int4pl, stype = int)",
        "CREATE AGGREGATE",
    ),
    ("create table t2 (a int)", "CREATE TABLE"),
    ("alter table t2 owner to ro", "ALTER TABLE"),
    ("drop owned by ro", "DROP OWNED"),
    (
        "select count(*) from pg_class where relname in ('t', 'sq', 't2')",
        "2",
    ),
    (
        "select count(*) from pg_proc where proname in ('f', 'ag')",
        "2",
    ),
    ("set spg.database = 'r'", "SET"),
    (
        "select count(*) from pg_class where relname in ('t', 'sq')",
        "2",
    ),
    (
        "select count(*) from pg_proc where proname in ('f', 'ag')",
        "2",
    ),
    ("set search_path = pg_catalog", "SET"),
    ("drop owned by ro", "DROP OWNED"),
    (
        "select count(*) from pg_class where relname in ('t', 'sq')",
        "0",
    ),
    (
        "select count(*) from pg_proc where proname in ('f', 'ag')",
        "0",
    ),
    ("reset search_path", "RESET"),
    ("drop role ro", "DROP ROLE"),
];

const OTHER_ACLS: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create role rn login", "CREATE ROLE"),
    ("create database r", "CREATE DATABASE"),
    ("create database q", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create schema s", "CREATE SCHEMA"),
    ("create table s.t (a int)", "CREATE TABLE"),
    ("alter table s.t owner to ro", "ALTER TABLE"),
    ("create table p (a int)", "CREATE TABLE"),
    ("alter table p owner to ro", "ALTER TABLE"),
    ("set search_path = s, public", "SET"),
    (
        "drop role ro",
        "ERROR:  role \"ro\" cannot be dropped because some objects depend on it\nDETAIL:  owner of table t\nowner of table p",
    ),
    ("set search_path = pg_catalog", "SET"),
    (
        "drop role ro",
        "ERROR:  role \"ro\" cannot be dropped because some objects depend on it\nDETAIL:  owner of table s.t\nowner of table public.p",
    ),
    ("reset search_path", "RESET"),
    ("create schema sg", "CREATE SCHEMA"),
    ("grant usage on schema sg to ro", "GRANT"),
    ("create table t3 (a int)", "CREATE TABLE"),
    ("alter table t3 owner to ro", "ALTER TABLE"),
    ("grant select on t3 to public", "GRANT"),
    (
        "create function f3() returns int language sql as 'select 1'",
        "CREATE FUNCTION",
    ),
    ("alter function f3() owner to ro", "ALTER FUNCTION"),
    ("revoke execute on function f3() from public", "REVOKE"),
    ("grant execute on function f3() to rn", "GRANT"),
    ("create type e as enum ('a')", "CREATE TYPE"),
    ("alter type e owner to ro", "ALTER TYPE"),
    ("grant usage on type e to rn", "GRANT"),
    ("create schema so authorization ro", "CREATE SCHEMA"),
    ("grant usage on schema so to rn", "GRANT"),
    ("set spg.database = 'q'", "SET"),
    ("create schema sh", "CREATE SCHEMA"),
    ("grant usage on schema sh to ro", "GRANT"),
    ("drop owned by ro", "DROP OWNED"),
    ("set spg.database = 'postgres'", "SET"),
    ("create table w (a int)", "CREATE TABLE"),
    ("alter table w owner to ro", "ALTER TABLE"),
    ("grant select on w to public", "GRANT"),
    ("reassign owned by ro to rn", "REASSIGN OWNED"),
    (
        "select relacl from pg_class where relname = 'w'",
        "{rn=arwdDxtm/rn,=r/rn}",
    ),
    ("set spg.database = 'r'", "SET"),
    ("select has_schema_privilege('ro', 'sg', 'USAGE')", "t"),
    (
        "select relacl from pg_class where relname = 't3'",
        "{ro=arwdDxtm/ro,=r/ro}",
    ),
    (
        "select proacl from pg_proc where proname = 'f3'",
        "{ro=X/ro,rn=X/ro}",
    ),
    (
        "select typacl from pg_type where typname = 'e'",
        "{=U/ro,ro=U/ro,rn=U/ro}",
    ),
    (
        "select nspacl from pg_namespace where nspname = 'so'",
        "{ro=UC/ro,rn=U/ro}",
    ),
    ("reassign owned by ro to rn", "REASSIGN OWNED"),
    (
        "select relacl from pg_class where relname = 't3'",
        "{rn=arwdDxtm/rn,=r/rn}",
    ),
    (
        "select proacl from pg_proc where proname = 'f3'",
        "{rn=X/rn}",
    ),
    (
        "select typacl from pg_type where typname = 'e'",
        "{=U/rn,rn=U/rn}",
    ),
    (
        "select nspacl from pg_namespace where nspname = 'so'",
        "{rn=UC/rn}",
    ),
    ("drop owned by ro", "DROP OWNED"),
    ("set spg.database = 'postgres'", "SET"),
    ("drop owned by ro", "DROP OWNED"),
    ("drop role ro", "DROP ROLE"),
];
