//! 9.2.0 — GRANT and REVOKE on built-in functions and aggregates, as on
//! PostgreSQL 18.6, where the login role is the bootstrap superuser that
//! owns the built-ins; here the login role is `admin`. They were refused
//! as missing. Each database keeps its own list for a built-in function,
//! type or language; a call the list refuses is refused, before any row is
//! read; `ON PROCEDURE` and `ON FUNCTION` take only their own kind.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn builtin_functions_take_grants() {
    check(GRANTS);
}

#[test]
fn each_database_keeps_its_own_list() {
    check(PER_DATABASE);
}

#[test]
fn the_word_names_the_kind() {
    check(KINDS);
}

/// A renamed role, the overload a call's argument reaches, a WARNING that
/// still writes the default out, and a language's list per database.
#[test]
fn renames_overloads_and_languages() {
    check(EDGES);
}

/// A built-in's grant option, and the initial lists pg_dump compares each
/// built-in's `proacl` with: the same, so a dump grants and revokes nothing.
#[test]
fn grant_options_and_initial_lists() {
    check(GRANT_OPTION);
}

const GRANTS: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create role rx login", "CREATE ROLE"),
    (
        "select proacl from pg_proc where oid = 'lower(text)'::regprocedure",
        "",
    ),
    (
        "revoke execute on function lower(text) from public",
        "REVOKE",
    ),
    (
        "select proacl from pg_proc where oid = 'lower(text)'::regprocedure",
        "{postgres=X/postgres}",
    ),
    ("grant execute on function lower(text) to ro", "GRANT"),
    (
        "select proacl from pg_proc where oid = 'lower(text)'::regprocedure",
        "{postgres=X/postgres,ro=X/postgres}",
    ),
    (
        "select has_function_privilege('ro', 'lower(text)', 'execute'), has_function_privilege('rx', 'lower(text)', 'execute')",
        "t|f",
    ),
    ("set role rx", "SET"),
    (
        "select lower('A')",
        "ERROR:  permission denied for function lower",
    ),
    ("select upper('A')", "A"),
    ("reset role", "RESET"),
    ("set role ro", "SET"),
    ("select lower('A')", "a"),
    ("reset role", "RESET"),
    (
        "revoke execute on function pg_catalog.lower(text) from ro",
        "REVOKE",
    ),
    (
        "grant execute on function lower to rx",
        "ERROR:  function name \"lower\" is not unique\nHINT:  Specify the argument list to select the function unambiguously.",
    ),
    ("grant execute on function lower(text) to rx", "GRANT"),
    (
        "select proacl from pg_proc where oid = 'lower(text)'::regprocedure",
        "{postgres=X/postgres,rx=X/postgres}",
    ),
    ("revoke all on function lower(text) from rx", "REVOKE"),
    ("grant execute on function lower(text) to public", "GRANT"),
    (
        "select proacl from pg_proc where oid = 'lower(text)'::regprocedure",
        "{postgres=X/postgres,=X/postgres}",
    ),
    (
        "grant execute on function nosuch(int) to rx",
        "ERROR:  function nosuch(integer) does not exist",
    ),
    (
        "grant execute on function lower(int) to rx",
        "ERROR:  function lower(integer) does not exist",
    ),
    (
        "revoke execute on all functions in schema pg_catalog from rx",
        "REVOKE",
    ),
    (
        "grant execute on procedure lower(text) to rx",
        "ERROR:  lower(text) is not a procedure",
    ),
    ("grant execute on routine lower(text) to rx", "GRANT"),
    (
        "select proacl from pg_proc where oid = 'lower(text)'::regprocedure",
        "{postgres=X/postgres,=X/postgres,rx=X/postgres}",
    ),
    ("grant execute on function sum(int) to rx", "GRANT"),
    (
        "select proacl from pg_proc where oid = 'sum(int)'::regprocedure",
        "{=X/postgres,postgres=X/postgres,rx=X/postgres}",
    ),
    ("revoke execute on function sum(int) from rx", "REVOKE"),
    ("create database r", "CREATE DATABASE"),
    ("grant execute on function upper(text) to rx", "GRANT"),
    ("set spg.database = 'r'", "SET"),
    (
        "select proacl from pg_proc where oid = 'upper(text)'::regprocedure",
        "",
    ),
    ("set spg.database = 'postgres'", "SET"),
    (
        "select proacl from pg_proc where oid = 'upper(text)'::regprocedure",
        "{=X/postgres,postgres=X/postgres,rx=X/postgres}",
    ),
    (
        "drop role rx",
        "ERROR:  role \"rx\" cannot be dropped because some objects depend on it\nDETAIL:  privileges for function lower(text)\nprivileges for function upper(text)",
    ),
    ("revoke execute on function upper(text) from rx", "REVOKE"),
    (
        "drop role rx",
        "ERROR:  role \"rx\" cannot be dropped because some objects depend on it\nDETAIL:  privileges for function lower(text)",
    ),
    ("drop role ro", "DROP ROLE"),
];

const PER_DATABASE: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create role rx login", "CREATE ROLE"),
    (
        "create function uf() returns int language sql as 'select 1'",
        "CREATE FUNCTION",
    ),
    (
        "create procedure up() language sql as 'select 1'",
        "CREATE PROCEDURE",
    ),
    (
        "grant execute on procedure uf() to rx",
        "ERROR:  uf() is not a procedure",
    ),
    (
        "grant execute on function up() to rx",
        "ERROR:  up() is not a function",
    ),
    ("grant execute on routine up() to rx", "GRANT"),
    ("grant execute on procedure up() to rx", "GRANT"),
    (
        "grant execute on function uf, up to ro",
        "ERROR:  could not find a function named \"up\"",
    ),
    (
        "select proname, proacl from pg_proc where proname in ('uf', 'up') order by 1",
        "uf|\nup|{=X/admin,admin=X/admin,rx=X/admin}",
    ),
    (
        "select proacl from pg_proc where proname = 'pg_ls_dir' order by oid",
        "{postgres=X/postgres}\n{postgres=X/postgres}",
    ),
    (
        "select proacl from pg_proc where proname = 'pg_ls_waldir'",
        "{postgres=X/postgres,pg_monitor=X/postgres}",
    ),
    ("grant execute on function pg_ls_waldir() to rx", "GRANT"),
    (
        "select proacl from pg_proc where proname = 'pg_ls_waldir'",
        "{postgres=X/postgres,pg_monitor=X/postgres,rx=X/postgres}",
    ),
    (
        "revoke execute on function upper(text) from public",
        "REVOKE",
    ),
    (
        "select proacl from pg_proc where oid = 'upper(text)'::regprocedure",
        "{postgres=X/postgres}",
    ),
    ("create table tt (a text)", "CREATE TABLE"),
    ("insert into tt values ('x')", "INSERT 0 1"),
    ("create view vu as select upper(a) from tt", "CREATE VIEW"),
    ("grant select on tt, vu to rx", "GRANT"),
    ("set role rx", "SET"),
    (
        "select * from vu",
        "ERROR:  permission denied for function upper",
    ),
    (
        "select upper(a) from tt",
        "ERROR:  permission denied for function upper",
    ),
    (
        "select upper(a) from tt where false",
        "ERROR:  permission denied for function upper",
    ),
    ("select lower(int4range(1, 3))", "1"),
    ("reset role", "RESET"),
    ("revoke usage on type int4 from public", "REVOKE"),
    (
        "select typacl from pg_type where typname = 'int4'",
        "{postgres=U/postgres}",
    ),
    ("create database r", "CREATE DATABASE"),
    ("set spg.database = 'r'", "SET"),
    ("select typacl from pg_type where typname = 'int4'", ""),
    ("grant execute on function lower(text) to rx", "GRANT"),
    (
        "revoke execute on function lower(text) from public",
        "REVOKE",
    ),
    ("set spg.database = 'postgres'", "SET"),
    ("alter database r rename to r2", "ALTER DATABASE"),
    ("set spg.database = 'r2'", "SET"),
    (
        "select proacl from pg_proc where oid = 'lower(text)'::regprocedure",
        "{postgres=X/postgres,rx=X/postgres}",
    ),
    ("set spg.database = 'postgres'", "SET"),
    (
        "select proacl from pg_proc where oid = 'lower(text)'::regprocedure",
        "",
    ),
    (
        "drop role rx",
        "ERROR:  role \"rx\" cannot be dropped because some objects depend on it\nDETAIL:  privileges for function pg_ls_waldir()\nprivileges for function up()\nprivileges for table tt\nprivileges for view vu\n1 object in database r2",
    ),
    ("drop database r2", "DROP DATABASE"),
    ("create database r2", "CREATE DATABASE"),
    ("set spg.database = 'r2'", "SET"),
    (
        "select proacl from pg_proc where oid = 'lower(text)'::regprocedure",
        "",
    ),
    ("set spg.database = 'postgres'", "SET"),
    ("grant usage on type int4 to public", "GRANT"),
    ("drop owned by rx", "DROP OWNED"),
    ("drop role rx", "DROP ROLE"),
    ("drop owned by ro", "DROP OWNED"),
    ("drop role ro", "DROP ROLE"),
];

const KINDS: &[(&str, &str)] = &[
    ("create role rx login", "CREATE ROLE"),
    (
        "create function uf() returns int language sql as 'select 1'",
        "CREATE FUNCTION",
    ),
    (
        "create procedure up() language sql as 'select 1'",
        "CREATE PROCEDURE",
    ),
    (
        "create aggregate ag(int) (sfunc = int4pl, stype = int)",
        "CREATE AGGREGATE",
    ),
    (
        "grant execute on procedure uf to rx",
        "ERROR:  could not find a procedure named \"uf\"",
    ),
    (
        "grant execute on function up to rx",
        "ERROR:  could not find a function named \"up\"",
    ),
    (
        "grant execute on procedure ag(int) to rx",
        "ERROR:  ag(integer) is not a procedure",
    ),
    (
        "grant execute on procedure ag to rx",
        "ERROR:  could not find a procedure named \"ag\"",
    ),
    (
        "grant execute on procedure lower to rx",
        "ERROR:  could not find a procedure named \"lower\"",
    ),
    (
        "grant execute on procedure lower(text) to rx",
        "ERROR:  lower(text) is not a procedure",
    ),
    (
        "grant execute on procedure nosuch to rx",
        "ERROR:  could not find a procedure named \"nosuch\"",
    ),
    (
        "grant execute on procedure nosuch() to rx",
        "ERROR:  procedure nosuch() does not exist",
    ),
    (
        "grant execute on routine nosuch() to rx",
        "ERROR:  function nosuch() does not exist",
    ),
    (
        "grant execute on routine nosuch to rx",
        "ERROR:  could not find a function named \"nosuch\"",
    ),
    ("grant execute on function ag(int) to rx", "GRANT"),
    ("grant execute on routine ag(int), up, uf to rx", "GRANT"),
    (
        "grant execute on procedure pg_catalog.lower(text) to rx",
        "ERROR:  pg_catalog.lower(text) is not a procedure",
    ),
    (
        "revoke execute on procedure uf() from rx",
        "ERROR:  uf() is not a procedure",
    ),
    (
        "select proname, proacl from pg_proc where proname in ('uf', 'up', 'ag') order by 1",
        "ag|{=X/admin,admin=X/admin,rx=X/admin}\nuf|{=X/admin,admin=X/admin,rx=X/admin}\nup|{=X/admin,admin=X/admin,rx=X/admin}",
    ),
    ("drop owned by rx", "DROP OWNED"),
    ("drop role rx", "DROP ROLE"),
];

const EDGES: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    ("create role rx login", "CREATE ROLE"),
    ("create database r", "CREATE DATABASE"),
    ("grant execute on function lower(text) to rx", "GRANT"),
    ("alter role rx rename to ry", "ALTER ROLE"),
    (
        "select proacl from pg_proc where oid = 'lower(text)'::regprocedure",
        "{=X/postgres,postgres=X/postgres,ry=X/postgres}",
    ),
    ("alter role ry rename to rx", "ALTER ROLE"),
    (
        "revoke execute on function lower(anyrange) from public",
        "REVOKE",
    ),
    ("set role rx", "SET"),
    ("select lower('A')", "a"),
    (
        "select lower(int4range(1, 3))",
        "ERROR:  permission denied for function lower",
    ),
    ("reset role", "RESET"),
    (
        "create function f2() returns int language sql as 'select 1'",
        "CREATE FUNCTION",
    ),
    ("set role ro", "SET"),
    ("grant execute on function f2() to rx", "GRANT"),
    ("grant execute on function upper(text) to rx", "GRANT"),
    ("reset role", "RESET"),
    (
        "select proacl from pg_proc where proname = 'f2'",
        "{=X/admin,admin=X/admin}",
    ),
    (
        "select proacl from pg_proc where oid = 'upper(text)'::regprocedure",
        "{=X/postgres,postgres=X/postgres}",
    ),
    ("set spg.database = 'r'", "SET"),
    ("grant usage on language sql to rx", "GRANT"),
    (
        "select lanacl from pg_language where lanname = 'sql'",
        "{=U/postgres,postgres=U/postgres,rx=U/postgres}",
    ),
    (
        "drop role rx",
        "ERROR:  role \"rx\" cannot be dropped because some objects depend on it\nDETAIL:  privileges for language sql\n1 object in database postgres",
    ),
    ("set spg.database = 'postgres'", "SET"),
    ("select lanacl from pg_language where lanname = 'sql'", ""),
    (
        "select proacl from pg_proc where oid = 'upper(text)'::regprocedure",
        "{=X/postgres,postgres=X/postgres}",
    ),
    (
        "drop role rx",
        "ERROR:  role \"rx\" cannot be dropped because some objects depend on it\nDETAIL:  privileges for function lower(text)\n1 object in database r",
    ),
    ("drop owned by rx", "DROP OWNED"),
    ("set spg.database = 'r'", "SET"),
    ("drop owned by rx", "DROP OWNED"),
    ("set spg.database = 'postgres'", "SET"),
    ("drop role rx", "DROP ROLE"),
    ("drop function f2", "DROP FUNCTION"),
    ("drop role ro", "DROP ROLE"),
];

const GRANT_OPTION: &[(&str, &str)] = &[
    ("create role ro login", "CREATE ROLE"),
    (
        "select count(*) from pg_proc p left join pg_init_privs i on i.objoid = p.oid and i.classoid = 'pg_proc'::regclass where p.proacl is not null and p.oid < 16384 and i.initprivs::text is distinct from p.proacl::text",
        "0",
    ),
    (
        "grant execute on function upper(text) to ro with grant option",
        "GRANT",
    ),
    (
        "select has_function_privilege('ro', 'upper(text)', 'execute with grant option'), has_function_privilege('ro', 'lower(text)', 'execute with grant option')",
        "t|f",
    ),
    (
        "revoke grant option for execute on function upper(text) from ro",
        "REVOKE",
    ),
    (
        "select has_function_privilege('ro', 'upper(text)', 'execute with grant option'), has_function_privilege('ro', 'upper(text)', 'execute')",
        "f|t",
    ),
    ("revoke execute on function upper(text) from ro", "REVOKE"),
    ("drop role ro", "DROP ROLE"),
];
