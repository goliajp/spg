//! 9.2.0 — who owns what, database by database, as on PostgreSQL 18.6.
//! `CREATE DATABASE … OWNER role` gives the database to that role, which
//! must exist and which a role other than a superuser must be able to
//! become; the owner was dropped and the creator recorded. `DROP ROLE`
//! names the databases a role owns and the objects of the session's
//! database, and counts another database's (`4 objects in database r`);
//! it named every database's objects as the session's. `DROP OWNED` and
//! `REASSIGN OWNED` act on the session's database alone: run in one
//! database, they dropped, revoked and reassigned in every other.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn create_database_takes_its_owner() {
    check(OWNER_CLAUSE);
}

#[test]
fn drop_role_counts_another_database_s_objects() {
    check(OTHER_DATABASES);
    check(EVERY_KIND);
}

#[test]
fn reassign_owned_keeps_to_the_session_s_database() {
    check(REASSIGN);
}

const OWNER_CLAUSE: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create role rc login createdb", "CREATE ROLE"),
    ("create role rx login", "CREATE ROLE"),
    ("create database r owner ro", "CREATE DATABASE"),
    (
        "create database r1 with owner = ro template = template0",
        "CREATE DATABASE",
    ),
    ("create database r2 owner = \"ro\"", "CREATE DATABASE"),
    (
        "create database r3 owner nobody",
        "ERROR:  role \"nobody\" does not exist",
    ),
    (
        "create database r4 owner current_user",
        "ERROR:  syntax error at or near \"current_user\"",
    ),
    (
        "create database r5 owner session_user",
        "ERROR:  syntax error at or near \"session_user\"",
    ),
    (
        "select datname, datdba::regrole from pg_database where datname like 'r%' order by 1",
        "r|ro\nr1|ro\nr2|ro",
    ),
    (
        "drop role ro",
        "ERROR:  role \"ro\" cannot be dropped because some objects depend on it\nDETAIL:  owner of database r\nowner of database r1\nowner of database r2",
    ),
    ("set role rc", "SET"),
    ("create database q1 owner rc", "CREATE DATABASE"),
    (
        "create database q2 owner rx",
        "ERROR:  must be able to SET ROLE \"rx\"",
    ),
    ("create database q3", "CREATE DATABASE"),
    ("reset role", "RESET"),
    ("grant rx to rc", "GRANT ROLE"),
    ("set role rc", "SET"),
    ("create database q2 owner rx", "CREATE DATABASE"),
    ("reset role", "RESET"),
    (
        "select datname, datdba::regrole from pg_database where datname like 'q%' order by 1",
        "q1|rc\nq2|rx\nq3|rc",
    ),
    (
        "drop role rx",
        "ERROR:  role \"rx\" cannot be dropped because some objects depend on it\nDETAIL:  owner of database q2",
    ),
    ("set spg.database = 'r'", "SET"),
    ("select has_database_privilege('ro', 'r', 'create')", "t"),
    ("set role ro", "SET"),
    ("create schema s", "CREATE SCHEMA"),
    ("reset role", "RESET"),
    ("set spg.database = 'postgres'", "SET"),
    ("drop database q2", "DROP DATABASE"),
    ("drop role rx", "DROP ROLE"),
    ("alter database r owner to rc", "ALTER DATABASE"),
    (
        "drop role ro",
        "ERROR:  role \"ro\" cannot be dropped because some objects depend on it\nDETAIL:  owner of database r1\nowner of database r2\n1 object in database r",
    ),
];

const OTHER_DATABASES: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create database r", "CREATE DATABASE"),
    ("create database q", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create schema s authorization ro", "CREATE SCHEMA"),
    ("create table s.t (a int)", "CREATE TABLE"),
    ("alter table s.t owner to ro", "ALTER TABLE"),
    (
        "create function f() returns int language sql as 'select 1'",
        "CREATE FUNCTION",
    ),
    ("alter function f() owner to ro", "ALTER FUNCTION"),
    ("grant select on s.t to public", "GRANT"),
    ("create table u (a int)", "CREATE TABLE"),
    ("grant select on u to ro", "GRANT"),
    ("set spg.database = 'q'", "SET"),
    ("create table v (a int)", "CREATE TABLE"),
    ("alter table v owner to ro", "ALTER TABLE"),
    ("set spg.database = 'postgres'", "SET"),
    ("create table w (a int)", "CREATE TABLE"),
    ("alter table w owner to ro", "ALTER TABLE"),
    (
        "drop role ro",
        "ERROR:  role \"ro\" cannot be dropped because some objects depend on it\nDETAIL:  owner of table w\n4 objects in database r\n1 object in database q",
    ),
    ("set spg.database = 'r'", "SET"),
    (
        "drop role ro",
        "ERROR:  role \"ro\" cannot be dropped because some objects depend on it\nDETAIL:  owner of schema s\nowner of table s.t\nowner of function f()\nprivileges for table u\n1 object in database q\n1 object in database postgres",
    ),
    ("set spg.database = 'q'", "SET"),
    ("drop owned by ro", "DROP OWNED"),
    (
        "drop role ro",
        "ERROR:  role \"ro\" cannot be dropped because some objects depend on it\nDETAIL:  4 objects in database r\n1 object in database postgres",
    ),
    ("set spg.database = 'r'", "SET"),
    ("drop owned by ro", "DROP OWNED"),
    (
        "drop role ro",
        "ERROR:  role \"ro\" cannot be dropped because some objects depend on it\nDETAIL:  1 object in database postgres",
    ),
    ("set spg.database = 'postgres'", "SET"),
    ("drop owned by ro", "DROP OWNED"),
    ("drop role ro", "DROP ROLE"),
];

const EVERY_KIND: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create role rd login", "CREATE ROLE"),
    ("create database r", "CREATE DATABASE"),
    ("create database q", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create schema s authorization ro", "CREATE SCHEMA"),
    ("create table s.t (a int)", "CREATE TABLE"),
    ("alter table s.t owner to ro", "ALTER TABLE"),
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
    ("create type e as enum ('a')", "CREATE TYPE"),
    ("alter type e owner to ro", "ALTER TYPE"),
    ("create domain dm as int", "CREATE DOMAIN"),
    ("alter domain dm owner to ro", "ALTER DOMAIN"),
    ("create type ct as (a int)", "CREATE TYPE"),
    ("alter type ct owner to ro", "ALTER TYPE"),
    ("create sequence sq", "CREATE SEQUENCE"),
    ("alter sequence sq owner to ro", "ALTER SEQUENCE"),
    ("create view v as select 1 as x", "CREATE VIEW"),
    ("alter view v owner to ro", "ALTER VIEW"),
    ("create table u (a int)", "CREATE TABLE"),
    ("grant select on u to ro", "GRANT"),
    ("grant update (a) on u to ro", "GRANT"),
    ("create view vg as select 1 as x", "CREATE VIEW"),
    ("grant select on vg to ro", "GRANT"),
    ("create type eg as enum ('b')", "CREATE TYPE"),
    ("grant usage on type eg to ro", "GRANT"),
    (
        "create function g() returns int language sql as 'select 2'",
        "CREATE FUNCTION",
    ),
    ("grant execute on function g() to ro", "GRANT"),
    ("create schema sg", "CREATE SCHEMA"),
    ("grant usage on schema sg to ro", "GRANT"),
    (
        "alter default privileges for role rd grant select on tables to ro",
        "ALTER DEFAULT PRIVILEGES",
    ),
    ("set spg.database = 'q'", "SET"),
    ("create table w (a int)", "CREATE TABLE"),
    ("grant select on w to ro", "GRANT"),
    ("set spg.database = 'postgres'", "SET"),
    (
        "drop role ro",
        "ERROR:  role \"ro\" cannot be dropped because some objects depend on it\nDETAIL:  16 objects in database r\n1 object in database q",
    ),
    ("set spg.database = 'q'", "SET"),
    ("drop owned by ro", "DROP OWNED"),
    (
        "drop role ro",
        "ERROR:  role \"ro\" cannot be dropped because some objects depend on it\nDETAIL:  16 objects in database r",
    ),
    ("set spg.database = 'r'", "SET"),
    (
        "drop role ro",
        "ERROR:  role \"ro\" cannot be dropped because some objects depend on it\nDETAIL:  owner of schema s\nowner of table s.t\nowner of function f()\nowner of function ag(integer)\nowner of type e\nowner of type dm\nowner of type ct\nowner of sequence sq\nowner of view v\nprivileges for table u\nprivileges for column a of table u\nprivileges for view vg\nprivileges for type eg\nprivileges for function g()\nprivileges for schema sg\nprivileges for default privileges on new relations belonging to role rd",
    ),
    ("drop owned by ro", "DROP OWNED"),
    ("drop role ro", "DROP ROLE"),
    (
        "select count(*) from pg_proc where proname in ('f', 'ag')",
        "0",
    ),
    (
        "select count(*) from pg_type where typname in ('e', 'dm', 'ct')",
        "0",
    ),
    (
        "select count(*) from pg_class where relname in ('t', 'sq', 'v')",
        "0",
    ),
];

const REASSIGN: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create role rn login", "CREATE ROLE"),
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create schema s authorization ro", "CREATE SCHEMA"),
    ("create table t (a int)", "CREATE TABLE"),
    ("alter table t owner to ro", "ALTER TABLE"),
    (
        "create function f() returns int language sql as 'select 1'",
        "CREATE FUNCTION",
    ),
    ("alter function f() owner to ro", "ALTER FUNCTION"),
    ("create type e as enum ('a')", "CREATE TYPE"),
    ("alter type e owner to ro", "ALTER TYPE"),
    ("set spg.database = 'postgres'", "SET"),
    ("create table w (a int)", "CREATE TABLE"),
    ("alter table w owner to ro", "ALTER TABLE"),
    ("reassign owned by ro to rn", "REASSIGN OWNED"),
    (
        "select tableowner from pg_tables where tablename = 'w'",
        "rn",
    ),
    ("set spg.database = 'r'", "SET"),
    (
        "select tableowner from pg_tables where tablename = 't'",
        "ro",
    ),
    (
        "select nspowner::regrole from pg_namespace where nspname = 's'",
        "ro",
    ),
    (
        "select proowner::regrole from pg_proc where proname = 'f'",
        "ro",
    ),
    (
        "select typowner::regrole from pg_type where typname = 'e'",
        "ro",
    ),
    ("reassign owned by ro to rn", "REASSIGN OWNED"),
    (
        "select tableowner from pg_tables where tablename = 't'",
        "rn",
    ),
    (
        "select nspowner::regrole from pg_namespace where nspname = 's'",
        "rn",
    ),
    (
        "select proowner::regrole from pg_proc where proname = 'f'",
        "rn",
    ),
    (
        "select typowner::regrole from pg_type where typname = 'e'",
        "rn",
    ),
    ("drop role ro", "DROP ROLE"),
];
