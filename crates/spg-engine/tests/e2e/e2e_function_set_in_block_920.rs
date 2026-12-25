//! 9.2.0 — a function's SET clause ends with the call, in a transaction
//! block too. Where the first change of a setting in the block was made by
//! such a function's own body, the clause's value stayed in the session
//! after COMMIT and after ROLLBACK: with `SET search_path = own` on the
//! function, the statements that followed read and wrote `own`'s tables.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_local_setting_in_body_920::check;
use spg_engine::Engine;

const SETUP: &[&str] = &[
    "CREATE SCHEMA sess",
    "CREATE SCHEMA own",
    "CREATE TABLE sess.t (v text)",
    "CREATE TABLE own.t (v text)",
    "INSERT INTO sess.t VALUES ('session')",
    "INSERT INTO own.t VALUES ('function')",
    "CREATE FUNCTION sess.i_set() RETURNS int LANGUAGE plpgsql SET search_path = own \
     AS $$ BEGIN SET work_mem = '9MB'; RETURN 1; END $$",
    "CREATE FUNCTION sess.i_local() RETURNS int LANGUAGE plpgsql SET search_path = own \
     AS $$ BEGIN SET LOCAL work_mem = '9MB'; RETURN 1; END $$",
    "CREATE FUNCTION sess.m_other() RETURNS int LANGUAGE plpgsql SET work_mem = '8MB' \
     AS $$ BEGIN SET lock_timeout = '3s'; RETURN 1; END $$",
    "CREATE FUNCTION sess.boom() RETURNS int LANGUAGE plpgsql SET search_path = own \
     AS $$ BEGIN SET work_mem = '9MB'; RAISE EXCEPTION 'boom'; END $$",
];

const BOOM: &str = "ERROR:  P0001: boom";

fn engine(more: &[&str]) -> Engine {
    let mut e = Engine::new();
    for sql in SETUP.iter().chain(more) {
        e.execute(sql).unwrap();
    }
    e
}

/// `see` is the session's search_path, work_mem and lock_timeout, and the
/// row of the table `t` it reads.
fn sees(e: &mut Engine, see: &str) {
    let all = [
        "SHOW search_path",
        "SHOW work_mem",
        "SHOW lock_timeout",
        "SELECT v FROM t WHERE v IN ('session', 'function')",
    ];
    let want: Vec<&str> = see.split('|').collect();
    assert_eq!(want.len(), all.len());
    check(e, &all.into_iter().zip(want).collect::<Vec<_>>());
}

const FRESH: &[(&str, &str)] = &[("RESET ALL", ""), ("SET search_path = sess", "")];

/// `call`, answering `answer`, is all a block does; then what the session
/// sees after its COMMIT, and after its ROLLBACK.
fn alone_in_a_block(e: &mut Engine, call: &str, answer: &str, commit: &str, rollback: &str) {
    for (end, see) in [("COMMIT", commit), ("ROLLBACK", rollback)] {
        check(e, FRESH);
        check(e, &[("BEGIN", ""), (call, answer), (end, "")]);
        sees(e, see);
    }
}

const CLEAN: &str = "sess|4MB|0|session";
const KEPT: &str = "sess|9MB|0|session";

#[test]
fn a_path_clause_ends_with_the_call() {
    let mut e = engine(&[]);
    alone_in_a_block(&mut e, "SELECT sess.i_set()", "1", KEPT, CLEAN);
    alone_in_a_block(&mut e, "SELECT sess.i_local()", "1", CLEAN, CLEAN);
}

#[test]
fn a_security_definer_functions_path_ends_with_the_call() {
    let bodies = [
        ("d_set", "SET work_mem = '9MB'", KEPT),
        ("d_local", "SET LOCAL work_mem = '9MB'", CLEAN),
        (
            "d_cfg",
            "PERFORM set_config('work_mem', '9MB', false)",
            KEPT,
        ),
        (
            "d_cfgl",
            "PERFORM set_config('work_mem', '9MB', true)",
            CLEAN,
        ),
    ];
    let mut e = engine(&[]);
    for (name, body, commit) in bodies {
        let made = format!(
            "CREATE FUNCTION sess.{name}() RETURNS int LANGUAGE plpgsql SECURITY DEFINER \
             SET search_path = own AS $$ BEGIN {body}; RETURN 1; END $$"
        );
        e.execute(&made).unwrap();
        let call = format!("SELECT sess.{name}()");
        alone_in_a_block(&mut e, &call, "1", commit, CLEAN);
    }
}

#[test]
fn a_setting_the_clause_names_and_the_body_sets() {
    let mut e = engine(&[
        "CREATE FUNCTION sess.m_set() RETURNS int LANGUAGE plpgsql SET work_mem = '8MB' \
         AS $$ BEGIN SET work_mem = '2MB'; RETURN 1; END $$",
        "CREATE FUNCTION sess.m_local() RETURNS int LANGUAGE plpgsql SET work_mem = '8MB' \
         AS $$ BEGIN SET LOCAL work_mem = '2MB'; RETURN 1; END $$",
        "CREATE FUNCTION sess.path_set() RETURNS int LANGUAGE plpgsql SET search_path = own \
         AS $$ BEGIN SET search_path = own, sess; RETURN 1; END $$",
    ]);
    for (call, commit) in [
        ("SELECT sess.m_set()", "sess|2MB|0|session"),
        ("SELECT sess.m_local()", CLEAN),
        ("SELECT sess.m_other()", "sess|4MB|3s|session"),
        ("SELECT sess.path_set()", "own, sess|4MB|0|function"),
    ] {
        alone_in_a_block(&mut e, call, "1", commit, CLEAN);
    }
}

#[test]
fn an_error_in_the_body() {
    let mut e = engine(&[
        "CREATE FUNCTION sess.caught() RETURNS int LANGUAGE plpgsql SET search_path = own \
         AS $$ BEGIN BEGIN INSERT INTO t VALUES ('gone'); RAISE EXCEPTION 'boom'; \
         EXCEPTION WHEN OTHERS THEN NULL; END; RETURN 1; END $$",
    ]);
    // the COMMIT of a failed block is a ROLLBACK
    alone_in_a_block(&mut e, "SELECT sess.boom()", BOOM, CLEAN, CLEAN);
    alone_in_a_block(&mut e, "SELECT sess.caught()", "1", CLEAN, CLEAN);
}

#[test]
fn a_function_with_a_clause_calls_another() {
    let mut e = engine(&[
        "CREATE FUNCTION sess.outer_f() RETURNS text LANGUAGE plpgsql SET work_mem = '8MB' \
         AS $$ BEGIN PERFORM sess.i_local(); \
         RETURN current_setting('search_path') || '/' || current_setting('work_mem'); END $$",
    ]);
    alone_in_a_block(&mut e, "SELECT sess.outer_f()", "sess/9MB", CLEAN, CLEAN);
}

#[test]
fn a_savepoint_before_or_after_the_call() {
    let mut e = engine(&[]);
    check(&mut e, FRESH);
    check(
        &mut e,
        &[
            ("BEGIN", ""),
            ("SAVEPOINT a", ""),
            ("SELECT sess.i_set()", "1"),
            ("SHOW search_path", "sess"),
            ("SHOW work_mem", "9MB"),
            ("ROLLBACK TO a", ""),
        ],
    );
    sees(&mut e, CLEAN);
    check(&mut e, &[("COMMIT", "")]);
    sees(&mut e, CLEAN);

    check(&mut e, FRESH);
    check(
        &mut e,
        &[
            ("BEGIN", ""),
            ("SELECT sess.m_other()", "1"),
            ("SAVEPOINT a", ""),
            ("SELECT sess.i_set()", "1"),
            ("ROLLBACK TO a", ""),
        ],
    );
    sees(&mut e, "sess|4MB|3s|session");
    check(&mut e, &[("COMMIT", "")]);
    sees(&mut e, "sess|4MB|3s|session");

    check(&mut e, FRESH);
    check(
        &mut e,
        &[
            ("BEGIN", ""),
            ("SAVEPOINT a", ""),
            ("SELECT sess.boom()", BOOM),
            ("ROLLBACK TO a", ""),
        ],
    );
    sees(&mut e, CLEAN);
    check(&mut e, &[("COMMIT", "")]);
    sees(&mut e, CLEAN);
}

#[test]
fn a_procedure_that_calls_the_function() {
    let mut e = engine(&[
        "CREATE PROCEDURE sess.p_calls() LANGUAGE plpgsql \
         AS $$ BEGIN PERFORM sess.i_local(); INSERT INTO t VALUES ('by the procedure'); END $$",
        "CREATE PROCEDURE sess.p_ends() LANGUAGE plpgsql \
         AS $$ BEGIN PERFORM sess.i_set(); COMMIT; INSERT INTO t VALUES ('after its COMMIT'); \
         PERFORM sess.i_local(); ROLLBACK; INSERT INTO t VALUES ('after its ROLLBACK'); END $$",
    ]);
    alone_in_a_block(&mut e, "CALL sess.p_calls()", "", CLEAN, CLEAN);
    check(&mut e, FRESH);
    check(&mut e, &[("CALL sess.p_ends()", "")]);
    sees(&mut e, KEPT);
    let refused = "ERROR:  2D000: invalid transaction termination";
    alone_in_a_block(&mut e, "CALL sess.p_ends()", refused, CLEAN, CLEAN);
    check(
        &mut e,
        &[
            (
                "SELECT v FROM sess.t ORDER BY v",
                "after its ROLLBACK\nby the procedure\nsession",
            ),
            ("SELECT v FROM own.t ORDER BY v", "function"),
        ],
    );
}

#[test]
fn a_function_without_a_clause_keeps_what_it_sets() {
    let mut e = engine(&[
        "CREATE FUNCTION sess.plain_set() RETURNS int LANGUAGE plpgsql \
         AS $$ BEGIN SET search_path = own; RETURN 1; END $$",
        "CREATE FUNCTION sess.plain_local() RETURNS int LANGUAGE plpgsql \
         AS $$ BEGIN SET LOCAL search_path = own; RETURN 1; END $$",
        "CREATE FUNCTION sess.only_writes() RETURNS int LANGUAGE plpgsql SET search_path = own \
         AS $$ BEGIN INSERT INTO t VALUES ('w'); RETURN 1; END $$",
    ]);
    let own = "own|4MB|0|function";
    alone_in_a_block(&mut e, "SELECT sess.plain_set()", "1", own, CLEAN);
    alone_in_a_block(&mut e, "SELECT sess.plain_local()", "1", CLEAN, CLEAN);
    // a clause, and a body that sets nothing
    alone_in_a_block(&mut e, "SELECT sess.only_writes()", "1", CLEAN, CLEAN);
}

/// What `set_limit` writes into the session is kept at COMMIT, whatever made
/// the block's record of its settings before it, and undone by ROLLBACK.
#[test]
fn a_similarity_threshold_set_in_the_block_is_a_plain_set() {
    let show = "SHOW pg_trgm.similarity_threshold";
    let mut e = engine(&[]);
    check(&mut e, &[("CREATE EXTENSION pg_trgm", "")]);
    for (first, answer) in [
        ("SELECT sess.i_set()", "1"),
        ("SET LOCAL work_mem = '2MB'", ""),
        ("SELECT 1", "1"),
    ] {
        check(
            &mut e,
            &[
                ("SET pg_trgm.similarity_threshold = 0.4", ""),
                ("BEGIN", ""),
                (first, answer),
                ("SELECT set_limit(0.6)", "0.6"),
                ("COMMIT", ""),
                (show, "0.6"),
                ("BEGIN", ""),
                (first, answer),
                ("SELECT set_limit(0.7)", "0.7"),
                ("ROLLBACK", ""),
                (show, "0.6"),
                ("BEGIN", ""),
                (first, answer),
                ("SELECT set_limit(0.4)", "0.4"),
                ("SAVEPOINT a", ""),
                ("SELECT set_limit(0.45)", "0.45"),
                ("ROLLBACK TO a", ""),
                (show, "0.4"),
                ("COMMIT", ""),
                (show, "0.4"),
            ],
        );
    }
}
