//! 9.2.0 — a built-in type name a relation shadows. `'pg_catalog.int4range'::regtype`
//! under a table `public.int4range` named the table's row type; `ROW(4)::int4range`
//! answered with a debug dump of the value; a cast or a DROP naming a temporary
//! table's row type showed the key it is stored under. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn all(e: &mut Engine, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(run(e, sql), *want, "{sql}");
    }
}

#[test]
fn a_regtype_written_in_pg_catalog_is_the_built_in() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TABLE public.int4range(a int)", ""),
            ("CREATE TABLE public.r2(r int4range)", ""),
            (
                "SELECT 'public.int4range'::regtype::oid = 'pg_catalog.int4range'::regtype::oid",
                "f",
            ),
            (
                "SELECT n.nspname, t.typtype FROM pg_type t JOIN pg_namespace n \
                 ON n.oid = t.typnamespace WHERE t.oid = 'pg_catalog.int4range'::regtype",
                "pg_catalog|r",
            ),
            (
                "SELECT atttypid = 'pg_catalog.int4range'::regtype FROM pg_attribute \
                 WHERE attrelid = 'public.r2'::regclass AND attnum = 1",
                "t",
            ),
            (
                "SELECT format_type('pg_catalog.int4range'::regtype, NULL), \
                 format_type('public.int4range'::regtype, NULL)",
                "int4range|public.int4range",
            ),
            (
                "SELECT 'pg_catalog.int4range'::regtype, '\"pg_catalog\".int4range'::regtype, \
                 'PG_CATALOG.int4range'::regtype",
                "int4range|int4range|int4range",
            ),
            ("CREATE TABLE public.numrange(a int)", ""),
            (
                "SELECT 'pg_catalog.numrange'::regtype::oid = 'public.numrange'::regtype::oid, \
                 'pg_catalog.numrange'::regtype::oid = 3906",
                "f|t",
            ),
            ("SET search_path = public, pg_catalog", ""),
            (
                "SELECT format_type('pg_catalog.int4range'::regtype, NULL), \
                 format_type('public.int4range'::regtype, NULL)",
                "pg_catalog.int4range|int4range",
            ),
        ],
    );
}

#[test]
fn a_record_casts_to_no_range() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            (
                "SELECT ROW(4)::int4range",
                "ERROR:  42846: cannot cast type record to int4range",
            ),
            (
                "SELECT ROW(1, 2)::daterange",
                "ERROR:  42846: cannot cast type record to daterange",
            ),
            (
                "SELECT ROW(4)::int4multirange",
                "ERROR:  42846: cannot cast type record to int4multirange",
            ),
            ("CREATE TABLE public.int4range(a int)", ""),
            (
                "SELECT ROW(4)::int4range",
                "ERROR:  42846: cannot cast type record to int4range",
            ),
            (
                "SELECT ROW(4)::pg_catalog.numrange",
                "ERROR:  42846: cannot cast type record to numrange",
            ),
            ("SELECT (ROW(4)::public.int4range).a", "4"),
        ],
    );
}

#[test]
fn a_row_type_is_named_as_the_path_reaches_it() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TEMP TABLE text(a int)", ""),
            (
                "SELECT CAST(1 AS text)",
                "ERROR:  42846: cannot cast type integer to text",
            ),
            (
                "SELECT 1::pg_temp.text",
                "ERROR:  42846: cannot cast type integer to text",
            ),
            ("CREATE TEMP TABLE foo(a int)", ""),
            (
                "SELECT 1::foo",
                "ERROR:  42846: cannot cast type integer to foo",
            ),
            ("CREATE TABLE public.bar(a int)", ""),
            (
                "SELECT 1::public.bar",
                "ERROR:  42846: cannot cast type integer to bar",
            ),
            ("CREATE SCHEMA s", ""),
            ("CREATE TABLE s.baz(a int)", ""),
            (
                "SELECT 1::s.baz",
                "ERROR:  42846: cannot cast type integer to s.baz",
            ),
            ("CREATE TABLE public.int4(a int)", ""),
            (
                "SELECT 1::public.int4",
                "ERROR:  42846: cannot cast type integer to public.int4",
            ),
            ("CREATE TEMP TABLE t1(c text)", ""),
            ("CREATE TABLE public.p1(c text)", ""),
            (
                "DROP TABLE text",
                "ERROR:  2BP01: cannot drop table text because other objects depend on it\n\
                 DETAIL:  column c of table t1 depends on type text\n\
                 column c of table p1 depends on type text\n\
                 HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
            ),
            ("SELECT count(*) FROM pg_class WHERE relname = 'text'", "1"),
        ],
    );
}
