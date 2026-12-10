//! 9.2.0 — a prepared statement read again after the search path changes
//! keeps the parameter types PREPARE fixed, and takes its arguments as
//! those types before the new reading: with an enum `s7.text` and
//! `PREPARE r9 AS SELECT $1::text = 'a'::text` under
//! `search_path = s7, pg_catalog`, `EXECUTE r9('zz')` once the path no
//! longer lists `s7` is refused as an enum input, where SPG read the
//! parameter as the built-in text and answered `f`. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn all(e: &mut Engine, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(run(e, sql), *want, "{sql}");
    }
}

const ZZ: &str = "ERROR:  22P02: invalid input value for enum s7.text: \"zz\"";
const CHANGED: &str = "ERROR:  0A000: cached plan must not change result type";

#[test]
fn a_reread_prepared_statement_keeps_its_parameter_types() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s7", ""),
            ("CREATE TYPE s7.text AS ENUM ('a')", ""),
            ("SET search_path = s7, pg_catalog, public", ""),
            ("PREPARE r4 AS SELECT $1::text AS v", ""),
            ("EXECUTE r4('a')", "a"),
            ("PREPARE r9 AS SELECT $1::text = 'a'::text AS v", ""),
            ("EXECUTE r9('a')", "t"),
            (
                "PREPARE r12 AS SELECT length($1::text::pg_catalog.text) AS v",
                "",
            ),
            ("SET search_path = public", ""),
            // the argument is taken as the enum before the statement is read again
            ("EXECUTE r4('zz')", ZZ),
            ("EXECUTE r4('a')", CHANGED),
            ("EXECUTE r9('zz')", ZZ),
            ("EXECUTE r9('a')", "t"),
            ("EXECUTE r12('zz')", ZZ),
            ("EXECUTE r12('a')", "1"),
        ],
    );
}

/// A declared type the path shadows is the shadowing type, before and
/// after the path changes.
#[test]
fn a_declared_parameter_type_is_read_by_the_path_at_prepare() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s7", ""),
            ("CREATE TYPE s7.text AS ENUM ('a')", ""),
            ("SET search_path = s7, pg_catalog, public", ""),
            ("PREPARE r10(text) AS SELECT $1 = 'a' AS v", ""),
            ("EXECUTE r10('a')", "t"),
            ("EXECUTE r10('zz')", ZZ),
            ("SET search_path = public", ""),
            ("EXECUTE r10('zz')", ZZ),
            ("EXECUTE r10('a')", "t"),
        ],
    );
}

#[test]
fn a_parameter_fixed_as_the_built_in_meets_the_shadowing_type() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE SCHEMA s7", ""),
            ("CREATE TYPE s7.text AS ENUM ('a')", ""),
            ("PREPARE r11 AS SELECT $1::text = 'a'::text AS v", ""),
            ("EXECUTE r11('zz')", "f"),
            ("SET search_path = s7, pg_catalog, public", ""),
            // PostgreSQL names the enum `text` here, as this path shows it
            ("EXECUTE r11('zz')", ZZ),
            ("EXECUTE r11('a')", "t"),
        ],
    );
}
