//! 9.2.0 — an operator written with its schema, a default grant, a
//! publication's schemas, and the event triggers and operators of a
//! dropped database stay with the database they belong to, as on
//! PostgreSQL 18.6: `OPERATOR(s.===)` reaches this database's `s`, a
//! default grant made and revoked here is seen here, renaming a schema
//! in one database leaves another's publication of a schema of that name
//! alone, a database made again under a dropped one's name starts
//! without its event triggers and operators, and a publication's number
//! and owner, and an extension's owner, are those of its own database.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn objects_stay_with_their_database() {
    check(PER_DATABASE);
}

// a publication outside the datadir's own database has a number, and its
// owner is its own, not that of one of the same name in another database
#[test]
fn a_publication_s_number_and_owner_are_its_database_s() {
    check(PUBLICATION_OIDS);
    check(PUBLICATION_OWNERS);
    check(PUBLICATION_ROLES);
}

#[test]
fn an_extension_keeps_its_owner_through_a_database_rename() {
    check(EXTENSION_OWNER);
}

// a dropped publication, or a dropped database's publications and
// extensions, leave no owner behind to bring a dropped role back
#[test]
fn a_dropped_object_s_owner_goes_with_it() {
    check(DROPPED_OWNERS);
}

const PER_DATABASE: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create schema s", "CREATE SCHEMA"),
    (
        "create function f_eq(int, text) returns bool language sql as 'select $1::text = $2'",
        "CREATE FUNCTION",
    ),
    (
        "create operator s.=== (leftarg = int, rightarg = text, function = f_eq)",
        "CREATE OPERATOR",
    ),
    ("select 1 operator(s.===) '1'", "t"),
    ("create table s.t (a int)", "CREATE TABLE"),
    (
        "create publication ps for tables in schema s",
        "CREATE PUBLICATION",
    ),
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create schema s", "CREATE SCHEMA"),
    (
        "create function f_ne(int, text) returns bool language sql as 'select $1::text <> $2'",
        "CREATE FUNCTION",
    ),
    (
        "create operator s.=== (leftarg = int, rightarg = text, function = f_ne)",
        "CREATE OPERATOR",
    ),
    ("select 1 operator(s.===) '1'", "f"),
    (
        "alter default privileges grant select on tables to ro",
        "ALTER DEFAULT PRIVILEGES",
    ),
    ("select count(*) from pg_default_acl", "1"),
    ("create table y (a int)", "CREATE TABLE"),
    ("select has_table_privilege('ro', 'y', 'select')", "t"),
    (
        "alter default privileges revoke select on tables from ro",
        "ALTER DEFAULT PRIVILEGES",
    ),
    ("select count(*) from pg_default_acl", "0"),
    ("create table y2 (a int)", "CREATE TABLE"),
    ("select has_table_privilege('ro', 'y2', 'select')", "f"),
    ("create table s.t (a int)", "CREATE TABLE"),
    (
        "create publication ps for tables in schema s",
        "CREATE PUBLICATION",
    ),
    ("set spg.database = 'postgres'", "SET"),
    ("select count(*) from pg_default_acl", "0"),
    ("alter schema s rename to s2", "ALTER SCHEMA"),
    (
        "select p.pubname, n.nspname from pg_publication_namespace pn join pg_publication p on p.oid = pn.pnpubid join pg_namespace n on n.oid = pn.pnnspid",
        "ps|s2",
    ),
    ("set spg.database = 'r'", "SET"),
    (
        "select p.pubname, n.nspname from pg_publication_namespace pn join pg_publication p on p.oid = pn.pnpubid join pg_namespace n on n.oid = pn.pnnspid",
        "ps|s",
    ),
    (
        "select pubname, schemaname, tablename from pg_publication_tables",
        "ps|s|t",
    ),
    (
        "create function evf() returns event_trigger language plpgsql as $$ begin raise notice 'ddl in r'; end $$",
        "CREATE FUNCTION",
    ),
    (
        "create event trigger evt on ddl_command_start execute function evf()",
        "CREATE EVENT TRIGGER",
    ),
    ("create table z (a int)", "CREATE TABLE"),
    (
        "create function g_eq(int, int) returns bool language sql as 'select $1 = $2'",
        "CREATE FUNCTION",
    ),
    (
        "create operator ~~~ (leftarg = int, rightarg = int, function = g_eq)",
        "CREATE OPERATOR",
    ),
    ("select 1 ~~~ 1", "t"),
    ("set spg.database = 'postgres'", "SET"),
    ("drop database r", "DROP DATABASE"),
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("select evtname from pg_event_trigger", ""),
    (
        "select count(*) from pg_operator where oprname = '~~~'",
        "0",
    ),
    ("create table z (a int)", "CREATE TABLE"),
];

const PUBLICATION_OIDS: &[(&str, &str)] = &[
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create schema s", "CREATE SCHEMA"),
    ("create table s.t (a int)", "CREATE TABLE"),
    ("create table u (a int)", "CREATE TABLE"),
    (
        "create publication ps for tables in schema s",
        "CREATE PUBLICATION",
    ),
    ("create publication pt for table u", "CREATE PUBLICATION"),
    (
        "select oid is null, pubname from pg_publication order by 2",
        "f|ps\nf|pt",
    ),
    (
        "select pnpubid is null, pnnspid::regnamespace from pg_publication_namespace",
        "f|s",
    ),
    (
        "select prpubid is null, prrelid::regclass from pg_publication_rel",
        "f|u",
    ),
    ("set spg.database = 'postgres'", "SET"),
    ("create publication pp", "CREATE PUBLICATION"),
    (
        "select oid is null, pubname from pg_publication order by 2",
        "f|pp",
    ),
];

const PUBLICATION_OWNERS: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create role rw login", "CREATE ROLE"),
    ("create publication ps", "CREATE PUBLICATION"),
    ("alter publication ps owner to rw", "ALTER PUBLICATION"),
    ("create database r owner ro", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create extension hstore", "CREATE EXTENSION"),
    ("create publication ps", "CREATE PUBLICATION"),
    ("alter publication ps owner to ro", "ALTER PUBLICATION"),
    (
        "select pubname, pubowner::regrole, oid is null from pg_publication",
        "ps|ro|f",
    ),
    (
        "select extname, extowner::regrole::text = current_user from pg_extension where extname = 'hstore'",
        "hstore|t",
    ),
    ("set spg.database = 'postgres'", "SET"),
    (
        "select pubname, pubowner::regrole from pg_publication",
        "ps|rw",
    ),
    ("alter publication ps rename to ps2", "ALTER PUBLICATION"),
    ("set spg.database = 'r'", "SET"),
    (
        "select pubname, pubowner::regrole from pg_publication",
        "ps|ro",
    ),
    ("set spg.database = 'postgres'", "SET"),
    ("drop publication ps2", "DROP PUBLICATION"),
    ("set spg.database = 'r'", "SET"),
    (
        "select pubname, pubowner::regrole from pg_publication",
        "ps|ro",
    ),
    ("set spg.database = 'postgres'", "SET"),
    ("alter database r rename to r2", "ALTER DATABASE"),
    ("set spg.database = 'r2'", "SET"),
    (
        "select pubname, pubowner::regrole, oid is null from pg_publication",
        "ps|ro|f",
    ),
    (
        "select extname, extowner::regrole::text = current_user from pg_extension where extname = 'hstore'",
        "hstore|t",
    ),
    ("set spg.database = 'postgres'", "SET"),
    ("drop database r2", "DROP DATABASE"),
    ("create database r2", "CREATE DATABASE"),
    ("set spg.database = 'r2'", "SET"),
    ("set role ro", "SET"),
    (
        "create publication ps",
        "ERROR:  permission denied for database r2",
    ),
    ("reset role", "RESET"),
    ("select pubname, pubowner::regrole from pg_publication", ""),
];

const EXTENSION_OWNER: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create database r owner ro", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("set role ro", "SET"),
    ("create extension hstore", "CREATE EXTENSION"),
    ("reset role", "RESET"),
    (
        "select extname, extowner::regrole from pg_extension where extname = 'hstore'",
        "hstore|ro",
    ),
    ("set spg.database = 'postgres'", "SET"),
    ("alter database r rename to r2", "ALTER DATABASE"),
    ("set spg.database = 'r2'", "SET"),
    (
        "select extname, extowner::regrole from pg_extension where extname = 'hstore'",
        "hstore|ro",
    ),
    ("set spg.database = 'postgres'", "SET"),
];

const DROPPED_OWNERS: &[(&str, &str)] = &[
    ("create role ra login", "CREATE ROLE"),
    ("create role rb login", "CREATE ROLE"),
    ("create role rc login", "CREATE ROLE"),
    ("create publication pa", "CREATE PUBLICATION"),
    ("alter publication pa owner to ra", "ALTER PUBLICATION"),
    ("drop publication pa", "DROP PUBLICATION"),
    ("drop role ra", "DROP ROLE"),
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create publication pb", "CREATE PUBLICATION"),
    ("alter publication pb owner to rb", "ALTER PUBLICATION"),
    ("set spg.database = 'postgres'", "SET"),
    ("drop database r", "DROP DATABASE"),
    ("drop role rb", "DROP ROLE"),
    ("create database r owner rc", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("set role rc", "SET"),
    ("create extension hstore", "CREATE EXTENSION"),
    ("reset role", "RESET"),
    ("set spg.database = 'postgres'", "SET"),
    ("drop database r", "DROP DATABASE"),
    ("drop role rc", "DROP ROLE"),
    (
        "select count(*) from pg_roles where rolname in ('ra', 'rb', 'rc')",
        "0",
    ),
];

const PUBLICATION_ROLES: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create role rw login", "CREATE ROLE"),
    ("create publication ps", "CREATE PUBLICATION"),
    ("alter publication ps owner to rw", "ALTER PUBLICATION"),
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("create publication ps", "CREATE PUBLICATION"),
    ("alter publication ps owner to ro", "ALTER PUBLICATION"),
    (
        "drop role ro",
        "ERROR:  role \"ro\" cannot be dropped because some objects depend on it\nDETAIL:  owner of publication ps",
    ),
    ("drop owned by ro", "DROP OWNED"),
    ("select pubname from pg_publication", ""),
    ("drop role ro", "DROP ROLE"),
    ("set spg.database = 'postgres'", "SET"),
    (
        "select pubname, pubowner::regrole from pg_publication",
        "ps|rw",
    ),
    (
        "drop role rw",
        "ERROR:  role \"rw\" cannot be dropped because some objects depend on it\nDETAIL:  owner of publication ps",
    ),
];
