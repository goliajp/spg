//! 9.2.0 — a statement outside a transaction block that leaves early (a
//! panic, a cancel, a wait on a lock) still puts back the local settings
//! its bodies made, and leaves nothing for the next statement on the
//! thread; an entry a statement runs on its way (a prepared statement, a
//! read-only one, one a body runs for `UPDATE pg_settings`) is not where
//! the outer statement ends. Expected values are PostgreSQL 18.6's where it
//! has them.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::{CancelToken, Engine, EngineError};

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "SET my.x = '0'",
        "CREATE TABLE src (a int)",
        "INSERT INTO src VALUES (1)",
        "CREATE TABLE ub (id int PRIMARY KEY, v int)",
        "INSERT INTO ub VALUES (1, 10)",
        "CREATE FUNCTION f_loc() RETURNS text LANGUAGE plpgsql AS $$BEGIN \
         PERFORM set_config('my.x', 'fn', true); RETURN current_setting('my.x'); END$$",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

const BOOM: &str = "SELECT spg_injection_attach('planner_first_row_fetch', 'error:boom')";

#[test]
fn a_panic_in_a_body_and_the_warning_after_it() {
    let mut e = engine();
    e.execute(BOOM).unwrap();
    let r = e.execute(
        "DO $$BEGIN PERFORM set_config('my.x', 'p', true); SET LOCAL work_mem = '1MB'; \
         SET work_mem = '2MB'; PERFORM a FROM src; END$$",
    );
    assert!(matches!(r, Err(EngineError::Internal(_))), "{r:?}");
    e.injection_store().detach("planner_first_row_fetch");
    // put back when the panic ended the statement, not by the next one,
    // the plain SET too
    assert_eq!(
        run(
            &mut e,
            "SELECT current_setting('my.x'), current_setting('work_mem')"
        ),
        "0|4MB"
    );
    let _ = e.take_notices();
    e.execute("SET LOCAL work_mem = '3MB'").unwrap();
    // the top of a statement is the top again: the warning, and VACUUM
    let warned = e.take_notices();
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert_eq!(
        run(
            &mut e,
            "SELECT current_setting('my.x'), current_setting('work_mem')"
        ),
        "0|4MB"
    );
    assert!(e.execute("VACUUM src").is_ok());
    assert_eq!(
        run(
            &mut e,
            "DO $$BEGIN PERFORM set_config('my.x', 'q', true); END$$"
        ),
        ""
    );
    assert_eq!(run(&mut e, "SELECT current_setting('my.x')"), "0");
}

#[test]
fn a_panic_in_a_with_query_write_leaves_nothing_on_the_thread() {
    let mut broken = engine();
    for sql in [
        "CREATE TABLE tl (a int PRIMARY KEY, b int)",
        "CREATE FUNCTION trg_p() RETURNS trigger LANGUAGE plpgsql AS \
         $$BEGIN PERFORM a FROM src; RETURN new; END$$",
        "CREATE TRIGGER p BEFORE INSERT ON tl FOR EACH ROW EXECUTE FUNCTION trg_p()",
        BOOM,
    ] {
        broken.execute(sql).unwrap();
    }
    let r = broken.execute("WITH x AS (INSERT INTO tl VALUES (1, 1) RETURNING a) SELECT a FROM x");
    assert!(matches!(r, Err(EngineError::Internal(_))), "{r:?}");
    // another session this thread serves next
    let mut e = engine();
    for sql in [
        "CREATE TABLE tl (a int PRIMARY KEY, b int)",
        "CREATE TABLE lg (t text)",
        "CREATE FUNCTION trg_l() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         INSERT INTO lg VALUES (tg_name || ' sees ' || current_setting('my.x')); \
         PERFORM set_config('my.x', tg_name || tg_op, true); RETURN NULL; END$$",
        "CREATE TRIGGER a1 AFTER INSERT ON tl FOR EACH ROW EXECUTE FUNCTION trg_l()",
        "CREATE TRIGGER s9 AFTER INSERT ON tl FOR EACH STATEMENT EXECUTE FUNCTION trg_l()",
    ] {
        e.execute(sql).unwrap();
    }
    assert_eq!(run(&mut e, "INSERT INTO tl VALUES (7, 1)"), "");
    assert_eq!(
        run(&mut e, "SELECT t FROM lg ORDER BY ctid"),
        "a1 sees 0\ns9 sees a1INSERT"
    );
    assert_eq!(run(&mut e, "SELECT current_setting('my.x')"), "0");
}

#[test]
fn a_cancel_that_arrives_while_the_statement_runs_puts_local_settings_back() {
    // the flag is looked at by the top statement's scan, not in a body
    let scan = "(SELECT count(*) FROM generate_series(1, 9000000) g)";
    let sql = format!("SELECT f_loc(), {scan}, {scan}, {scan}");
    let mut e = engine();
    // uncancelled it runs far past the moment the cancel comes
    let began = std::time::Instant::now();
    e.execute(&sql).unwrap();
    let whole = began.elapsed();
    e.execute("SET my.x = '0'").unwrap();
    assert!(whole >= std::time::Duration::from_millis(500), "{whole:?}");
    let flag = std::sync::atomic::AtomicBool::new(false);
    let r = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        e.execute_with_cancel(&sql, CancelToken::from_flag(&flag))
    });
    assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
    assert_eq!(run(&mut e, "SELECT current_setting('my.x')"), "0");
}

#[test]
fn a_lock_wait_puts_local_settings_back_before_the_rerun() {
    let mut e = engine();
    let t1 = e.alloc_tx_id();
    e.execute_in("BEGIN", t1).unwrap();
    e.execute_in("UPDATE ub SET v = 20 WHERE id = 1", t1)
        .unwrap();
    let sql = "DO $$BEGIN PERFORM set_config('my.x', 'w', true); SET work_mem = '2MB'; \
               UPDATE ub SET v = 30 WHERE id = 1; END$$";
    let r = e.execute(sql);
    assert!(matches!(r, Err(EngineError::LockWouldBlock)), "{r:?}");
    // the statement runs again from the start: its plain SET is taken back
    assert_eq!(
        run(
            &mut e,
            "SELECT current_setting('my.x'), current_setting('work_mem')"
        ),
        "0|4MB"
    );
    e.execute_in("COMMIT", t1).unwrap();
    e.execute(sql).unwrap();
    assert_eq!(
        run(
            &mut e,
            "SELECT current_setting('my.x'), current_setting('work_mem'), (SELECT v FROM ub)"
        ),
        "0|2MB|30"
    );
}

#[test]
fn entries_that_do_not_pass_the_statement_boundary() {
    let mut e = engine();
    assert!(e.execute_readonly("SELECT f_loc()").is_err());
    assert_eq!(run(&mut e, "SELECT current_setting('my.x')"), "0");
    let p = e.prepare("SELECT set_config('my.x', 'pp', true)").unwrap();
    e.execute_prepared(p, &[]).unwrap();
    assert_eq!(run(&mut e, "SELECT current_setting('my.x')"), "0");
}

// UPDATE pg_settings runs a query of its own, through an entry; in a body
// that query does not end the statement the body runs in
#[test]
fn an_update_of_pg_settings_in_a_body_does_not_end_its_statement() {
    let mut e = engine();
    for sql in [
        "CREATE TABLE lgp (n serial, t text)",
        "CREATE TABLE tp1 (a int)",
        "CREATE FUNCTION trg_ps() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         SET LOCAL my.x = 'a'; UPDATE pg_settings SET setting = '2MB' WHERE name = 'work_mem'; \
         INSERT INTO lgp (t) VALUES (current_setting('my.x') || ' ' || current_setting('work_mem')); \
         RETURN new; END$$",
        "CREATE TRIGGER ps BEFORE INSERT ON tp1 FOR EACH ROW EXECUTE FUNCTION trg_ps()",
        "CREATE TABLE tp2 (a int)",
        "CREATE FUNCTION trg_ps2() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         SET LOCAL work_mem = '1MB'; \
         UPDATE pg_settings SET setting = '2MB' WHERE name = 'work_mem'; SET LOCAL my.x = 'c'; \
         INSERT INTO lgp (t) VALUES (current_setting('my.x') || ' ' || current_setting('work_mem')); \
         RETURN new; END$$",
        "CREATE TRIGGER ps2 BEFORE INSERT ON tp2 FOR EACH ROW EXECUTE FUNCTION trg_ps2()",
    ] {
        e.execute(sql).unwrap();
    }
    let read = "SELECT current_setting('my.x'), current_setting('work_mem')";
    let logged = |e: &mut Engine| {
        let out = run(e, "SELECT t FROM lgp ORDER BY n");
        e.execute("DELETE FROM lgp").unwrap();
        e.execute("RESET work_mem").unwrap();
        out
    };
    assert_eq!(
        run(
            &mut e,
            "INSERT INTO tp1 VALUES (1) RETURNING a, current_setting('my.x'), current_setting('work_mem')"
        ),
        "1|a|2MB"
    );
    assert_eq!(run(&mut e, read), "0|2MB", "P1");
    assert_eq!(logged(&mut e), "a 2MB");
    assert_eq!(
        run(
            &mut e,
            "INSERT INTO tp2 VALUES (1), (2) \
             RETURNING a, current_setting('my.x'), current_setting('work_mem')"
        ),
        "1|c|2MB\n2|c|2MB"
    );
    assert_eq!(run(&mut e, read), "0|2MB", "P2");
    assert_eq!(logged(&mut e), "c 2MB\nc 2MB");
    assert_eq!(
        run(
            &mut e,
            "DO $$BEGIN SET LOCAL my.x = 'd'; \
             UPDATE pg_settings SET setting = '3MB' WHERE name = 'work_mem'; \
             INSERT INTO lgp (t) VALUES (current_setting('my.x') || ' ' || \
             current_setting('work_mem')); END$$"
        ),
        ""
    );
    assert_eq!(run(&mut e, read), "0|3MB", "P3");
    assert_eq!(logged(&mut e), "d 3MB");
}

// a query a body runs for `UPDATE pg_settings` panics inside a block that
// catches it: the panic ends that query, not the statement around it, so
// the body's SET LOCAL lasts until the statement ends (PostgreSQL 18.6, with
// an ordinary error in the inner query)
#[test]
fn a_panic_caught_inside_a_body_does_not_end_its_statement() {
    let mut e = engine();
    for sql in [
        "CREATE TABLE lgn (n serial, t text)",
        "CREATE TABLE tn (a int)",
        "CREATE FUNCTION trg_n() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         SET LOCAL my.x = 't'; \
         BEGIN UPDATE pg_settings SET setting = '2MB' WHERE name = 'work_mem'; \
         EXCEPTION WHEN OTHERS THEN NULL; END; \
         INSERT INTO lgn (t) VALUES (current_setting('my.x') || ' ' || current_setting('work_mem')); \
         RETURN new; END$$",
        "CREATE TRIGGER n BEFORE INSERT ON tn FOR EACH ROW EXECUTE FUNCTION trg_n()",
        BOOM,
    ] {
        e.execute(sql).unwrap();
    }
    let r = e.execute(
        "DO $$BEGIN SET LOCAL my.x = 'a'; \
         BEGIN UPDATE pg_settings SET setting = '2MB' WHERE name = 'work_mem'; \
         EXCEPTION WHEN OTHERS THEN NULL; END; \
         INSERT INTO lgn (t) VALUES (current_setting('my.x') || ' ' || current_setting('work_mem')); END$$",
    );
    assert!(r.is_ok(), "{r:?}");
    let r = e.execute("INSERT INTO tn VALUES (1)");
    assert!(r.is_ok(), "{r:?}");
    e.injection_store().detach("planner_first_row_fetch");
    assert_eq!(run(&mut e, "SELECT t FROM lgn ORDER BY n"), "a 4MB\nt 4MB");
    assert_eq!(
        run(
            &mut e,
            "SELECT current_setting('my.x'), current_setting('work_mem')"
        ),
        "0|4MB"
    );
}

// a statement that fails outside a transaction block, and a ROLLBACK in a
// procedure, take back the plain SETs made since, as an aborted
// transaction does in PostgreSQL 18.6
#[test]
fn a_failed_statement_takes_back_its_plain_settings() {
    let mut e = engine();
    for sql in [
        "CREATE TABLE lgf (n serial, t text)",
        "CREATE TABLE tf (a int)",
        "CREATE FUNCTION trg_f() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         PERFORM set_config('my.x', 'failing', true); SET work_mem = '2MB'; \
         PERFORM 1/0; RETURN new; END$$",
        "CREATE TRIGGER f BEFORE INSERT ON tf FOR EACH ROW EXECUTE FUNCTION trg_f()",
        "CREATE PROCEDURE p_r() LANGUAGE plpgsql AS $$BEGIN \
         PERFORM set_config('my.x', 'r1', true); SET work_mem = '2MB'; ROLLBACK; \
         INSERT INTO lgf (t) VALUES ('rb ' || current_setting('my.x') || ' ' || \
         current_setting('work_mem')); SET work_mem = '3MB'; SET LOCAL my.x = 'r2'; COMMIT; \
         INSERT INTO lgf (t) VALUES ('cm ' || current_setting('my.x') || ' ' || \
         current_setting('work_mem')); END$$",
        "CREATE PROCEDURE p_fail() LANGUAGE plpgsql AS $$BEGIN SET LOCAL my.x = 'f1'; \
         COMMIT; SET LOCAL my.x = 'f2'; SET work_mem = '5MB'; PERFORM 1/0; END$$",
    ] {
        e.execute(sql).unwrap();
    }
    let read = "SELECT current_setting('my.x'), current_setting('work_mem')";
    let zero = "ERROR:  22012: division by zero";
    let r = run(&mut e, "DO $$BEGIN SET my.x = 'kept?'; PERFORM 1/0; END$$");
    assert!(r.starts_with(zero), "{r}");
    assert_eq!(run(&mut e, read), "0|4MB", "R7");
    let r = run(&mut e, "INSERT INTO tf VALUES (1)");
    assert!(r.starts_with(zero), "{r}");
    assert_eq!(run(&mut e, read), "0|4MB", "T4");
    assert_eq!(run(&mut e, "CALL p_r()"), "");
    assert_eq!(run(&mut e, read), "0|3MB", "P1");
    assert_eq!(
        run(&mut e, "SELECT t FROM lgf ORDER BY n"),
        "rb 0 4MB\ncm 0 3MB",
        "P1"
    );
    e.execute("RESET work_mem").unwrap();
    let r = run(&mut e, "CALL p_fail()");
    assert!(r.starts_with(zero), "{r}");
    assert_eq!(run(&mut e, read), "0|4MB", "P4");
}
