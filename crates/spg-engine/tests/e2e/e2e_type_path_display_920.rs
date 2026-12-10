//! 9.2.0 — how a type of a built-in's name shows under a path that lists a
//! schema before `pg_catalog`: `$user` there is the role's schema, as it
//! is when the name is read. With a role bob3, a table `bob3.text` and
//! `search_path = "$user", pg_catalog`, SPG read `NULL::text` as
//! `bob3.text` but showed it as `bob3.text`, where PostgreSQL 18.6 shows
//! `text`. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn all(e: &mut Engine, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(run(e, sql), *want, "{sql}");
    }
}

#[test]
fn a_user_schema_on_the_path_is_the_role_when_a_type_shows() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE ROLE bob3", ""),
            ("CREATE SCHEMA bob3 AUTHORIZATION bob3", ""),
            ("CREATE TABLE bob3.text (x int)", ""),
            ("CREATE TYPE bob3.uuid AS ENUM ('q')", ""),
            ("GRANT ALL ON ALL TABLES IN SCHEMA bob3 TO bob3", ""),
            ("SET ROLE bob3", ""),
            ("SET search_path = \"$user\", pg_catalog", ""),
            (
                "SELECT pg_typeof(NULL::text), 'text'::regtype, \
                 format_type('bob3.text'::regtype, NULL)",
                "text|text|text",
            ),
            (
                "SELECT pg_typeof('q'::uuid), 'uuid'::regtype, \
                 format_type('bob3.uuid'::regtype, NULL)",
                "uuid|uuid|uuid",
            ),
            // the built-ins they shadow
            (
                "SELECT format_type(25, NULL), 'pg_catalog.uuid'::regtype",
                "pg_catalog.text|pg_catalog.uuid",
            ),
            ("RESET ROLE", ""),
        ],
    );
}

/// A built-in type a user type or row type of its name shadows shows with
/// `pg_catalog` in regtype output, `format_type` and `pg_typeof`; SPG
/// showed `text`, which DDL built from that text read back as the user
/// type. A type with an SQL name of its own (`integer`, `numeric`) shows
/// bare whatever the path.
#[test]
fn a_shadowed_built_in_shows_with_pg_catalog() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s8", ""),
            ("CREATE TYPE s8.text AS ENUM ('a')", ""),
            ("CREATE TYPE s8.uuid AS ENUM ('a')", ""),
            ("CREATE TYPE s8.numeric AS ENUM ('a')", ""),
            ("CREATE TYPE s8.int4 AS ENUM ('a')", ""),
            ("CREATE TABLE s8.date (x int)", ""),
            ("SET search_path = s8, pg_catalog, public", ""),
            (
                "SELECT 'pg_catalog.text'::regtype, format_type(25, NULL), \
                 pg_typeof('x'::pg_catalog.text)",
                "pg_catalog.text|pg_catalog.text|pg_catalog.text",
            ),
            (
                "SELECT 'pg_catalog.text[]'::regtype, format_type(1009, NULL), 1009::regtype",
                "pg_catalog.text[]|pg_catalog.text[]|pg_catalog.text[]",
            ),
            (
                "SELECT format_type(2950, NULL), format_type(2951, NULL), 2950::regtype, \
                 pg_typeof('a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::pg_catalog.uuid)",
                "pg_catalog.uuid|pg_catalog.uuid[]|pg_catalog.uuid|pg_catalog.uuid",
            ),
            (
                "SELECT format_type(1082, NULL), pg_typeof('2026-01-02'::pg_catalog.date), \
                 'pg_catalog.date'::regtype",
                "pg_catalog.date|pg_catalog.date|pg_catalog.date",
            ),
            (
                "SELECT format_type(1700, NULL), format_type(23, NULL), 23::regtype, \
                 pg_typeof(1.5), pg_typeof(1::pg_catalog.int4)",
                "numeric|integer|integer|numeric|integer",
            ),
            ("SELECT 'text'::regtype", "text"),
            ("SET search_path = s8, public", ""),
            (
                "SELECT 'pg_catalog.text'::regtype, format_type(25, NULL), 2950::regtype",
                "text|text|uuid",
            ),
        ],
    );
}

/// An array name, `x[]` or `_x`, the path shadows names the shadowing
/// type's array; SPG looked it up only by its whole spelling and found the
/// built-in's array.
#[test]
fn a_shadowed_array_name_names_the_shadowing_types_array() {
    let mut e = Engine::new();
    let arr = |t: &str| format!("(SELECT typarray FROM pg_type WHERE oid = '{t}'::regtype)");
    let same = format!(
        "SELECT 'text[]'::regtype::oid = {s}, '_text'::regtype::oid = {s}, \
         'date[]'::regtype::oid = {d}",
        s = arr("s8.text"),
        d = arr("s8.date"),
    );
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s8", ""),
            ("CREATE TYPE s8.text AS ENUM ('a')", ""),
            ("CREATE TABLE s8.date (x int)", ""),
            ("SET search_path = s8, pg_catalog, public", ""),
            (&same, "t|t|t"),
            (
                "SELECT 'text[]'::regtype, '_text'::regtype, 'date[]'::regtype",
                "text[]|text[]|date[]",
            ),
            ("SET search_path = s8, public", ""),
            (
                "SELECT 'text[]'::regtype::oid, '_text'::regtype::oid",
                "1009|1009",
            ),
        ],
    );
}
