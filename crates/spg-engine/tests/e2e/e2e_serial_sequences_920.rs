//! 9.2.0 — a `serial` column's sequence exists from CREATE TABLE, as on
//! PostgreSQL 18.6, so a value a failed or rolled-back insert drew is never
//! handed out again (SPG made the sequence at the first successful insert
//! and gave the value back), and the default's draw sets `currval` and
//! `lastval`. `ALTER TABLE … ADD COLUMN id serial` numbers the existing
//! rows in the column's own type: it stored bigints in an integer column,
//! and a sort that spilled them crashed the server. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn all(e: &mut Engine, steps: &[(&str, &str)]) {
    for (sql, want) in steps {
        let got = run(e, sql);
        if want.is_empty() || !want.starts_with("ERROR") {
            assert_eq!(got, *want, "{sql}");
        } else {
            assert!(got.starts_with(want), "{sql}: {got}");
        }
    }
}

#[test]
fn a_value_a_failed_or_rolled_back_insert_drew_is_not_handed_out_again() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            (
                "CREATE TABLE sq (id serial PRIMARY KEY, c int CHECK (c > 0))",
                "",
            ),
            ("INSERT INTO sq (c) VALUES (-1)", "ERROR:  23514"),
            ("INSERT INTO sq (c) VALUES (1)", ""),
            ("SELECT max(id) FROM sq", "2"),
            ("BEGIN", ""),
            ("INSERT INTO sq (c) VALUES (1)", ""),
            ("ROLLBACK", ""),
            ("INSERT INTO sq (c) VALUES (1)", ""),
            ("SELECT max(id) FROM sq", "4"),
            (
                "INSERT INTO sq (c) SELECT v FROM (VALUES (1), (-1)) t(v)",
                "ERROR:  23514",
            ),
            ("INSERT INTO sq (c) VALUES (1)", ""),
            ("SELECT max(id) FROM sq", "7"),
            ("SELECT currval('sq_id_seq'), lastval()", "7|7"),
            ("CREATE TABLE bigs (id bigserial, c int CHECK (c > 0))", ""),
            ("INSERT INTO bigs (c) VALUES (-1)", "ERROR:  23514"),
            ("INSERT INTO bigs (c) VALUES (1)", ""),
            ("SELECT id FROM bigs", "2"),
        ],
    );
}

#[test]
fn a_serial_added_to_a_table_numbers_its_rows_in_its_own_type() {
    let mut e = Engine::new();
    all(
        &mut e,
        &[
            ("CREATE TABLE ac (c int CHECK (c > 0))", ""),
            ("INSERT INTO ac VALUES (5), (6)", ""),
            ("ALTER TABLE ac ADD COLUMN id serial", ""),
            (
                "SELECT c, id, pg_typeof(id) FROM ac ORDER BY id",
                "5|1|integer\n6|2|integer",
            ),
            ("SET work_mem = '64kB'", ""),
            ("SELECT id FROM ac ORDER BY id DESC", "2\n1"),
            ("INSERT INTO ac (c) VALUES (-1)", "ERROR:  23514"),
            ("INSERT INTO ac (c) VALUES (7)", ""),
            ("SELECT max(id) FROM ac", "4"),
            ("BEGIN", ""),
            ("INSERT INTO ac (c) VALUES (8)", ""),
            ("ROLLBACK", ""),
            ("INSERT INTO ac (c) VALUES (9)", ""),
            ("SELECT max(id), currval('ac_id_seq') FROM ac", "6|6"),
            ("CREATE TABLE sm (c int)", ""),
            ("INSERT INTO sm VALUES (1)", ""),
            ("ALTER TABLE sm ADD COLUMN id smallserial", ""),
            ("SELECT id, pg_typeof(id) FROM sm", "1|smallint"),
        ],
    );
}
