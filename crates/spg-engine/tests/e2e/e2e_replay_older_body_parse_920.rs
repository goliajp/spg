//! 9.1.0 stored a routine's body whatever its text, and ran some this
//! release does not parse: a COLLATE in a BETWEEN's lower bound, a table with
//! two PRIMARY KEY clauses. A log of 9.1.0 with such a body is refused where
//! it creates the routine, not at each later call; what a body names is
//! left to its calls.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn replay(e: &mut Engine, sql: &str) -> String {
    e.replay_as_older_release(true);
    let out = spg_engine::replaying_committed(|| run(e, sql));
    e.replay_as_older_release(false);
    out
}

fn engine() -> Engine {
    let mut e = Engine::new();
    assert_eq!(
        run(&mut e, "CREATE TABLE z (k int PRIMARY KEY, t text)"),
        ""
    );
    e
}

/// `body` as a `sql` function and procedure, and as a `plpgsql` function,
/// trigger function and procedure.
fn routines(body: &str) -> [String; 5] {
    let block = format!("BEGIN {body}; END");
    [
        format!("CREATE FUNCTION f1() RETURNS void LANGUAGE sql AS $f$ {body} $f$"),
        format!("CREATE PROCEDURE f2() LANGUAGE sql AS $f$ {body} $f$"),
        format!("CREATE FUNCTION f3() RETURNS void LANGUAGE plpgsql AS $f$ {block} $f$"),
        format!("CREATE FUNCTION f4() RETURNS trigger LANGUAGE plpgsql AS $f$ {block} $f$"),
        format!("CREATE PROCEDURE f5() LANGUAGE plpgsql AS $f$ {block} $f$"),
    ]
}

const UNPARSED: &[&str] = &[
    "DELETE FROM z WHERE t BETWEEN 'a' COLLATE \"C\" AND 'z'",
    "INSERT INTO z VALUES (1, 'x') ON CONFLICT (z.k) DO UPDATE SET t = 'y'",
    "CREATE TABLE y (a int PRIMARY KEY, b int, PRIMARY KEY (a))",
    "DELETE FROM z WHERE k IN (SELECT 1, 2)",
    "DELETE FROM z WHERE (k, t) IN (SELECT 1)",
    "DELETE FRM z",
];

#[test]
fn an_older_body_a_call_cannot_parse_is_refused_when_created() {
    for body in UNPARSED {
        for sql in routines(body) {
            let mut e = engine();
            let client = run(&mut e, &sql);
            assert!(client.starts_with("ERROR:  42"), "{sql}: {client}");
            assert_eq!(replay(&mut e, &sql), client, "{sql}");
        }
    }
}

#[test]
fn an_older_body_that_parses_is_stored_whatever_it_names() {
    for body in [
        "DELETE FROM z WHERE nosuch = 1",
        "DELETE FROM nosuch",
        "DELETE FROM z WHERE nosuch(k)",
        "DELETE FROM z WHERE t BETWEEN 'a' AND 'z' COLLATE \"C\"",
    ] {
        for sql in routines(body) {
            assert_eq!(replay(&mut engine(), &sql), "", "{sql}");
        }
    }
}

#[test]
fn an_older_body_is_not_parsed_with_check_function_bodies_off() {
    let mut e = engine();
    assert_eq!(run(&mut e, "SET check_function_bodies = off"), "");
    for body in UNPARSED {
        for sql in routines(body) {
            let sql = sql.replacen("CREATE", "CREATE OR REPLACE", 1);
            assert_eq!(replay(&mut e, &sql), "", "{sql}");
        }
    }
}
