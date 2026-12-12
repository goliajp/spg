//! 9.2.0 — outside a transaction block, a `SET LOCAL` or a
//! `set_config(…, true)` that a DO block, a trigger body or a function
//! makes lasts until the top-level statement ends: PostgreSQL 18.6 runs
//! the statement in an implicit transaction. SPG ignored the `SET LOCAL`
//! with a warning and put the `set_config` back as soon as it returned.
//! A block with an EXCEPTION clause takes back what it set; a COMMIT in a
//! procedure ends the transaction they were made in. Expected values are
//! PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

pub(crate) fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "SET my.x = '0'",
        "CREATE SCHEMA s",
        "CREATE TABLE s.only_s (a int)",
        "CREATE TABLE t2 (a int)",
        "CREATE TABLE log (n serial, m text)",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

// an error is compared up to its message: a body's adds the query it ran
pub(crate) fn check(e: &mut Engine, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        let got = run(e, sql);
        let got = match got.split_once("\nQUERY:") {
            Some((head, _)) if want.starts_with("ERROR:") => String::from(head),
            _ => got,
        };
        assert_eq!(got, *want, "{sql}");
    }
}

fn logged(e: &mut Engine) -> String {
    let out = run(e, "SELECT m FROM log ORDER BY n");
    e.execute("DELETE FROM log").unwrap();
    out
}

#[test]
fn a_do_block_keeps_its_local_settings_until_the_statement_ends() {
    let mut e = engine();
    let _ = e.take_notices();
    check(
        &mut e,
        &[
            (
                "DO $$BEGIN PERFORM set_config('my.x', '1', true); \
                 INSERT INTO log (m) VALUES (current_setting('my.x')); END$$",
                "",
            ),
            ("SELECT current_setting('my.x')", "0"),
            (
                "DO $$BEGIN SET LOCAL work_mem = '1MB'; \
                 INSERT INTO log (m) VALUES (current_setting('work_mem')); END$$",
                "",
            ),
        ],
    );
    // a body's SET LOCAL is in the statement's transaction: no warning
    let warned = e.take_notices();
    assert!(
        !warned.iter().any(|n| n.message.contains("SET LOCAL")),
        "{warned:?}"
    );
    assert_eq!(logged(&mut e), "1\n1MB");
    check(
        &mut e,
        &[
            ("SHOW work_mem", "4MB"),
            (
                "DO $$BEGIN SET LOCAL search_path = s; PERFORM 1 FROM only_s; \
                 INSERT INTO public.log (m) VALUES (current_setting('search_path')); END$$",
                "",
            ),
            ("SHOW search_path", "\"$user\", public"),
            (
                "SELECT count(*) FROM only_s",
                "ERROR:  42P01: relation \"only_s\" does not exist",
            ),
            // the path the body took is the one its next statement reads
            (
                "DO $$BEGIN PERFORM set_config('search_path', 'nowhere', true); \
                 PERFORM 1 FROM t2; END$$",
                "ERROR:  42P01: relation \"t2\" does not exist",
            ),
            ("SHOW search_path", "\"$user\", public"),
            ("SELECT count(*) FROM t2", "0"),
            (
                "DO $$BEGIN PERFORM set_config('search_path', 's', true); PERFORM 1/0; END$$",
                "ERROR:  22012: division by zero",
            ),
            ("SHOW search_path", "\"$user\", public"),
            ("SELECT count(*) FROM t2", "0"),
        ],
    );
    assert_eq!(logged(&mut e), "s");
}

#[test]
fn a_trigger_body_keeps_its_local_settings_until_the_statement_ends() {
    let mut e = engine();
    for sql in [
        "CREATE TABLE tt (a int)",
        "CREATE FUNCTION trg() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         PERFORM set_config('my.x', new.a::text, true); RETURN new; END$$",
        "CREATE TRIGGER b BEFORE INSERT ON tt FOR EACH ROW EXECUTE FUNCTION trg()",
        "CREATE TABLE tu (a int)",
        "CREATE FUNCTION trg2() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         PERFORM set_config('search_path', 'nowhere', true); PERFORM 1 FROM t2; RETURN new; END$$",
        "CREATE TRIGGER b2 BEFORE INSERT ON tu FOR EACH ROW EXECUTE FUNCTION trg2()",
        "CREATE TABLE tv (a int)",
        "CREATE FUNCTION trg3() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         SET LOCAL work_mem = '9MB'; RETURN new; END$$",
        "CREATE TRIGGER b3 BEFORE INSERT ON tv FOR EACH ROW EXECUTE FUNCTION trg3()",
    ] {
        e.execute(sql).unwrap();
    }
    check(
        &mut e,
        &[
            (
                "INSERT INTO tt VALUES (7) RETURNING a, current_setting('my.x')",
                "7|7",
            ),
            ("SELECT current_setting('my.x')", "0"),
            (
                "INSERT INTO tu VALUES (1), (2)",
                "ERROR:  42P01: relation \"t2\" does not exist",
            ),
            ("SHOW search_path", "\"$user\", public"),
            ("SELECT count(*) FROM tu", "0"),
            (
                "INSERT INTO tv VALUES (1) RETURNING a, current_setting('work_mem')",
                "1|9MB",
            ),
            ("SHOW work_mem", "4MB"),
        ],
    );
}

#[test]
fn a_block_that_catches_an_error_takes_its_local_settings_back() {
    let mut e = engine();
    for sql in [
        "CREATE FUNCTION f_inner() RETURNS int LANGUAGE plpgsql AS $$BEGIN \
         PERFORM set_config('my.x', 'fi', true); PERFORM 1/0; RETURN 1; END$$",
        "CREATE FUNCTION f_outer() RETURNS text LANGUAGE plpgsql AS $$BEGIN \
         BEGIN PERFORM set_config('my.x', 'fo', true); PERFORM 1/0; \
         EXCEPTION WHEN others THEN NULL; END; RETURN current_setting('my.x'); END$$",
    ] {
        e.execute(sql).unwrap();
    }
    check(
        &mut e,
        &[
            (
                "DO $$BEGIN PERFORM set_config('my.x', 'a', true); \
                 BEGIN PERFORM set_config('my.x', 'b', true); PERFORM 1/0; \
                 EXCEPTION WHEN others THEN NULL; END; \
                 INSERT INTO log (m) VALUES (current_setting('my.x')); END$$",
                "",
            ),
            (
                "DO $$BEGIN BEGIN PERFORM f_inner(); EXCEPTION WHEN others THEN NULL; END; \
                 INSERT INTO log (m) VALUES (current_setting('my.x')); END$$",
                "",
            ),
            ("SELECT f_outer()", "0"),
            ("SELECT current_setting('my.x')", "0"),
        ],
    );
    assert_eq!(logged(&mut e), "a\n0");
}

#[test]
fn a_plain_set_after_a_local_one_stays() {
    let mut e = engine();
    check(
        &mut e,
        &[
            (
                "DO $$BEGIN SET LOCAL work_mem = '4MB'; SET work_mem = '5MB'; END$$",
                "",
            ),
            ("SHOW work_mem", "5MB"),
            ("RESET work_mem", ""),
            (
                "DO $$BEGIN SET work_mem = '6MB'; SET LOCAL work_mem = '7MB'; END$$",
                "",
            ),
            ("SHOW work_mem", "6MB"),
        ],
    );
}

#[test]
fn a_set_clause_keeps_only_the_settings_it_names() {
    let mut e = engine();
    e.execute(
        "CREATE FUNCTION f_cfg() RETURNS text LANGUAGE plpgsql SET work_mem = '8MB' AS $$BEGIN \
         PERFORM set_config('my.x', '9', true); RETURN current_setting('work_mem'); END$$",
    )
    .unwrap();
    check(
        &mut e,
        &[
            (
                "SELECT f_cfg(), current_setting('work_mem'), current_setting('my.x')",
                "8MB|4MB|9",
            ),
            ("SELECT current_setting('my.x')", "0"),
        ],
    );
}

#[test]
fn a_commit_in_a_procedure_ends_its_local_settings() {
    let mut e = engine();
    e.execute(
        "CREATE PROCEDURE p_c() LANGUAGE plpgsql AS $$BEGIN \
         PERFORM set_config('my.x', 'p1', true); COMMIT; \
         INSERT INTO log (m) VALUES (current_setting('my.x')); \
         PERFORM set_config('my.x', 'p2', true); \
         INSERT INTO log (m) VALUES (current_setting('my.x')); END$$",
    )
    .unwrap();
    check(
        &mut e,
        &[("CALL p_c()", ""), ("SELECT current_setting('my.x')", "0")],
    );
    assert_eq!(logged(&mut e), "0\np2");
}

#[test]
fn in_a_transaction_block_and_at_the_top_nothing_changes() {
    let mut e = engine();
    check(
        &mut e,
        &[
            ("BEGIN", ""),
            (
                "DO $$BEGIN PERFORM set_config('my.x', '4', true); END$$",
                "",
            ),
            ("SELECT current_setting('my.x')", "4"),
            ("COMMIT", ""),
            ("SELECT current_setting('my.x')", "0"),
        ],
    );
    let _ = e.take_notices();
    check(&mut e, &[("SET LOCAL work_mem = '3MB'", "")]);
    let warned = e.take_notices();
    assert!(
        warned
            .iter()
            .any(|n| n.message == "SET LOCAL can only be used in transaction blocks"),
        "{warned:?}"
    );
    check(&mut e, &[("SHOW work_mem", "4MB")]);
}

// what a body read is logged in order, one row per value
const LOG2: &str = "INSERT INTO log (m) VALUES (current_setting('my.x')), \
                    (current_setting('work_mem'));";

#[test]
fn an_exception_block_takes_back_what_it_set_and_nothing_older() {
    let mut e = engine();
    let body = |head: &str| format!("DO $${head} {LOG2} END$$");
    check(
        &mut e,
        &[
            (
                &body(
                    "BEGIN SET LOCAL work_mem = '1MB'; BEGIN SET LOCAL my.x = 'b'; \
                     SET work_mem = '2MB'; PERFORM 1/0; EXCEPTION WHEN others THEN NULL; END;",
                ),
                "",
            ),
            (
                "SELECT current_setting('my.x'), current_setting('work_mem')",
                "0|4MB",
            ),
            ("RESET work_mem", ""),
        ],
    );
    assert_eq!(logged(&mut e), "0\n1MB", "R1");
    check(
        &mut e,
        &[
            (
                &body(
                    "BEGIN SET LOCAL work_mem = '1MB'; BEGIN SET LOCAL my.x = 'b'; \
                     SET work_mem = '2MB'; EXCEPTION WHEN others THEN NULL; END;",
                ),
                "",
            ),
            (
                "SELECT current_setting('my.x'), current_setting('work_mem')",
                "0|2MB",
            ),
            ("RESET work_mem", ""),
            (
                "DO $$BEGIN BEGIN SET my.x = 'p'; PERFORM 1/0; \
                 EXCEPTION WHEN others THEN NULL; END; \
                 INSERT INTO log (m) VALUES (current_setting('my.x')); END$$",
                "",
            ),
            ("SELECT current_setting('my.x')", "0"),
            (
                "DO $$BEGIN SET LOCAL my.x = 'l'; SET my.x = 'p'; BEGIN SET LOCAL my.x = 'i'; \
                 PERFORM 1/0; EXCEPTION WHEN others THEN NULL; END; \
                 INSERT INTO log (m) VALUES (current_setting('my.x')); END$$",
                "",
            ),
            ("SELECT current_setting('my.x')", "p"),
            ("SET my.x = '0'", ""),
        ],
    );
    assert_eq!(logged(&mut e), "b\n2MB\n0\np", "R2, R3, R4");
    e.execute(
        "CREATE FUNCTION f_cfg() RETURNS text LANGUAGE plpgsql SET work_mem = '8MB' AS $$BEGIN \
         PERFORM set_config('my.x', '9', true); RETURN current_setting('work_mem'); END$$",
    )
    .unwrap();
    // what a block that rolls back wrote is gone with it: these say it
    let say = "RAISE NOTICE '% %', current_setting('my.x'), current_setting('work_mem');";
    let said = |e: &mut Engine, sql: &str| {
        let _ = e.take_notices();
        e.execute(sql).unwrap();
        let n: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
        n.join(", ")
    };
    let r5 = format!(
        "DO $$BEGIN BEGIN SET LOCAL my.x = 'o'; BEGIN SET LOCAL my.x = 'i'; \
         PERFORM 1/0; EXCEPTION WHEN others THEN {say} END; \
         SET LOCAL work_mem = '3MB'; PERFORM 1/0; \
         EXCEPTION WHEN others THEN {say} END; END$$"
    );
    assert_eq!(said(&mut e, &r5), "o 4MB, 0 4MB", "R5");
    check(
        &mut e,
        &[(
            "SELECT current_setting('my.x'), current_setting('work_mem')",
            "0|4MB",
        )],
    );
    let r6 = format!(
        "DO $$BEGIN BEGIN PERFORM f_cfg(); {say} PERFORM 1/0; \
         EXCEPTION WHEN others THEN NULL; END; {say} END$$"
    );
    assert_eq!(said(&mut e, &r6), "9 4MB, 0 4MB", "R6");
    check(&mut e, &[("SELECT current_setting('my.x')", "0")]);
    check(
        &mut e,
        &[
            (
                "DO $$BEGIN SET LOCAL my.x = 'a'; BEGIN SET my.x = 'q'; PERFORM 1/0; \
                 EXCEPTION WHEN others THEN NULL; END; \
                 INSERT INTO log (m) VALUES (current_setting('my.x')); END$$",
                "",
            ),
            ("SELECT current_setting('my.x')", "0"),
            (
                &body(
                    "BEGIN BEGIN SET LOCAL my.x = 'b'; SET work_mem = '2MB'; END; \
                     BEGIN SET LOCAL my.x = 'c'; PERFORM 1/0; \
                     EXCEPTION WHEN others THEN NULL; END;",
                ),
                "",
            ),
            (
                "SELECT current_setting('my.x'), current_setting('work_mem')",
                "0|2MB",
            ),
        ],
    );
    assert_eq!(logged(&mut e), "a\nb\n2MB", "R11, R12");
}

#[test]
fn a_set_clause_ends_only_its_own_parameters() {
    let mut e = engine();
    for sql in [
        "CREATE FUNCTION f_plain() RETURNS text LANGUAGE plpgsql SET work_mem = '8MB' AS \
         $$BEGIN SET work_mem = '9MB'; RETURN current_setting('work_mem'); END$$",
        "CREATE FUNCTION f_loc8() RETURNS text LANGUAGE plpgsql SET work_mem = '8MB' AS \
         $$BEGIN SET LOCAL work_mem = '9MB'; RETURN current_setting('work_mem'); END$$",
    ] {
        e.execute(sql).unwrap();
    }
    check(
        &mut e,
        &[
            ("SELECT f_plain(), current_setting('work_mem')", "9MB|9MB"),
            ("SHOW work_mem", "9MB"),
            ("RESET work_mem", ""),
            ("SELECT f_loc8(), current_setting('work_mem')", "9MB|4MB"),
            ("SHOW work_mem", "4MB"),
        ],
    );
}

#[test]
fn a_set_local_statement_warns_only_at_the_top() {
    let mut e = engine();
    for sql in [
        "CREATE TABLE ts (a int)",
        "CREATE FUNCTION trg_s() RETURNS trigger LANGUAGE plpgsql AS \
         $$BEGIN SET LOCAL my.x = 'stmt'; RETURN NULL; END$$",
        "CREATE TRIGGER s BEFORE INSERT ON ts FOR EACH STATEMENT EXECUTE FUNCTION trg_s()",
    ] {
        e.execute(sql).unwrap();
    }
    let _ = e.take_notices();
    check(&mut e, &[("SET LOCAL work_mem = '3MB'", "")]);
    let warned = e.take_notices();
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert_eq!(
        warned[0].message,
        "SET LOCAL can only be used in transaction blocks"
    );
    check(
        &mut e,
        &[
            ("SHOW work_mem", "4MB"),
            ("SET LOCAL my.y = 'v'", ""),
            (
                "SELECT current_setting('my.y', true) is null, current_setting('my.y', true)",
                "f|",
            ),
        ],
    );
    // a statement's notices last until the next one starts: each is read at once
    let quiet = |e: &mut Engine, sql: &str, want: &str| {
        let _ = e.take_notices();
        assert_eq!(run(e, sql), want, "{sql}");
        let warned = e.take_notices();
        assert!(warned.is_empty(), "{sql}: {warned:?}");
    };
    quiet(
        &mut e,
        "DO $$BEGIN SET LOCAL work_mem = '1MB'; EXECUTE 'SET LOCAL my.x = ''ex'''; \
         INSERT INTO log (m) VALUES (current_setting('work_mem') || ' ' || \
         current_setting('my.x')); END$$",
        "",
    );
    check(
        &mut e,
        &[(
            "SELECT current_setting('work_mem'), current_setting('my.x')",
            "4MB|0",
        )],
    );
    quiet(
        &mut e,
        "INSERT INTO ts VALUES (1) RETURNING a, current_setting('my.x')",
        "1|stmt",
    );
    check(&mut e, &[("SELECT current_setting('my.x')", "0")]);
    assert_eq!(logged(&mut e), "1MB ex");
}
