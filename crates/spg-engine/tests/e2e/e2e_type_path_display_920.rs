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
            ("RESET ROLE", ""),
        ],
    );
}
