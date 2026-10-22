//! 9.2.0 — the built-in aggregates' `pg_aggregate` rows and the text
//! `pg_get_function_arguments`, `pg_get_function_identity_arguments` and
//! `pg_get_function_result` give for a built-in function, as on
//! PostgreSQL 18.6. `pg_aggregate` had no built-in row and the three
//! answered NULL, so pg_dump stopped on a built-in aggregate anyone had
//! granted on (`query returned 0 rows instead of one: EXECUTE dumpAgg`).
//! `GRANT … ON TYPE` names a built-in by its `typname`, written with
//! `pg_catalog.` or bare: `char` is `"char"`, and `integer` names none.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn builtin_aggregates_and_signatures() {
    check(AGGREGATES);
    check(OTHER_LISTS);
}

#[test]
fn a_type_grant_names_a_typname() {
    check(TYPE_NAMES);
    check(CHAR);
    check(ALIASES);
}

const AGGREGATES: &[(&str, &str)] = &[
    (
        "select a.aggtransfn::text, a.aggtranstype::regtype, pg_get_function_arguments(p.oid), pg_get_function_identity_arguments(p.oid), p.proparallel from pg_aggregate a, pg_proc p where a.aggfnoid = p.oid and p.oid = 2108",
        "int4_sum|bigint|integer|integer|s",
    ),
    (
        "select pg_get_function_identity_arguments(oid), pg_get_function_arguments(oid), pg_get_function_result(oid) from pg_proc where oid in ('lower(text)'::regprocedure, 'pg_backup_start(text, boolean)'::regprocedure, 'jsonb_set(jsonb, text[], jsonb, boolean)'::regprocedure, 'generate_series(int, int)'::regprocedure, 'concat(\"any\")'::regprocedure, 'array_cat(anycompatiblearray, anycompatiblearray)'::regprocedure) order by oid",
        "anycompatiblearray, anycompatiblearray|anycompatiblearray, anycompatiblearray|anycompatiblearray\ntext|text|text\ninteger, integer|integer, integer|SETOF integer\nlabel text, fast boolean|label text, fast boolean DEFAULT false|pg_lsn\nVARIADIC \"any\"|VARIADIC \"any\"|text\njsonb_in jsonb, path text[], replacement jsonb, create_if_missing boolean|jsonb_in jsonb, path text[], replacement jsonb, create_if_missing boolean DEFAULT true|jsonb",
    ),
    (
        "select count(*) from pg_aggregate a where not exists (select 1 from pg_proc p where p.oid = a.aggfnoid)",
        "0",
    ),
    (
        "select count(*) from pg_proc p where p.prokind = 'a' and p.oid < 16384 and not exists (select 1 from pg_aggregate a where a.aggfnoid = p.oid)",
        "0",
    ),
];

const TYPE_NAMES: &[(&str, &str)] = &[
    ("create role rx login", "CREATE ROLE"),
    ("revoke all on type pg_catalog.int4 from public", "REVOKE"),
    ("grant usage on type pg_catalog.text to rx", "GRANT"),
    ("grant usage on type pg_catalog.\"varchar\" to rx", "GRANT"),
    ("grant usage on type \"char\" to rx", "GRANT"),
    (
        "grant usage on type public.int4 to rx",
        "ERROR:  type \"public.int4\" does not exist",
    ),
    (
        "grant usage on domain pg_catalog.int4 to rx",
        "ERROR:  \"pg_catalog.int4\" is not a domain",
    ),
    (
        "select typname, typacl from pg_type where typname in ('int4', 'text', 'varchar', 'char') order by 1",
        "char|{=U/postgres,postgres=U/postgres,rx=U/postgres}\nint4|{postgres=U/postgres}\ntext|{=U/postgres,postgres=U/postgres,rx=U/postgres}\nvarchar|{=U/postgres,postgres=U/postgres,rx=U/postgres}",
    ),
    ("grant usage on type int4 to public", "GRANT"),
    (
        "revoke all on type text, varchar, \"char\" from rx",
        "REVOKE",
    ),
    ("drop role rx", "DROP ROLE"),
];

const CHAR: &[(&str, &str)] = &[
    ("create role rx login", "CREATE ROLE"),
    ("grant usage on type \"char\" to rx", "GRANT"),
    (
        "select oid, typname, typacl from pg_type where typacl is not null order by 1",
        "18|char|{=U/postgres,postgres=U/postgres,rx=U/postgres}",
    ),
    ("revoke usage on type \"char\" from rx", "REVOKE"),
    ("grant usage on type char to rx", "GRANT"),
    (
        "select oid, typname, typacl from pg_type where typacl is not null order by 1",
        "18|char|{=U/postgres,postgres=U/postgres,rx=U/postgres}",
    ),
    ("revoke usage on type char from rx", "REVOKE"),
    (
        "grant usage on type character varying to rx",
        "ERROR:  syntax error at or near \"varying\"",
    ),
    (
        "select oid, typname, typacl from pg_type where typacl is not null order by 1",
        "18|char|{=U/postgres,postgres=U/postgres}",
    ),
    (
        "revoke usage on type character varying from rx",
        "ERROR:  syntax error at or near \"varying\"",
    ),
    ("drop role rx", "DROP ROLE"),
];

const ALIASES: &[(&str, &str)] = &[
    ("create role rx login", "CREATE ROLE"),
    (
        "grant usage on type integer to rx",
        "ERROR:  type \"integer\" does not exist",
    ),
    (
        "grant usage on type int to rx",
        "ERROR:  type \"int\" does not exist",
    ),
    ("grant usage on type bpchar to rx", "GRANT"),
    ("grant usage on type varchar to rx", "GRANT"),
    ("grant usage on type timestamptz to rx", "GRANT"),
    ("grant usage on type bool to rx", "GRANT"),
    (
        "grant usage on type boolean to rx",
        "ERROR:  type \"boolean\" does not exist",
    ),
    (
        "grant usage on type double to rx",
        "ERROR:  type \"double\" does not exist",
    ),
    ("grant usage on type float8 to rx", "GRANT"),
    (
        "grant usage on type decimal to rx",
        "ERROR:  type \"decimal\" does not exist",
    ),
    (
        "select oid, typname from pg_type where typacl is not null order by 1",
        "16|bool\n701|float8\n1042|bpchar\n1043|varchar\n1184|timestamptz",
    ),
    ("drop owned by rx", "DROP OWNED"),
    ("drop role rx", "DROP ROLE"),
];

const OTHER_LISTS: &[(&str, &str)] = &[
    (
        "select oid, pg_get_function_identity_arguments(oid), pg_get_function_arguments(oid), pg_get_function_result(oid) from pg_proc where oid in (86, 222, 1644, 4302) order by oid",
        "86|cstring|cstring|pg_ddl_command\n222|double precision[], double precision|double precision[], double precision|double precision[]\n1644|||trigger\n4302|integer, integer, cstring, internal, integer, boolean|integer, integer, cstring, internal, integer, boolean|integer",
    ),
    (
        "select 'float8_accum(float8[], float8)'::regprocedure::oid, 'generate_series(int, int)'::regprocedure::oid",
        "222|1067",
    ),
];
