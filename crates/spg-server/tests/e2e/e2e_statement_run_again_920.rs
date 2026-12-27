//! 9.2.0 — a DO of a transaction block that changed something and then has
//! to wait for a table lock runs again from its start.
//!
//! What its first run did was not all taken back: the block counted a table
//! as taken from the committed database while its copy of it was the old
//! one, so the COMMIT lost rows others had committed to it.

use std::net::TcpStream;
use std::sync::mpsc;
use std::time::Duration;

use crate::common::wait_until;
use crate::e2e_drop_column_920::{across_restarts, reconnect, start};
use crate::e2e_error_position_900::{PgMessage, field, query};
use crate::e2e_notice_fields_920::extended;
use crate::e2e_table_locks_920::{ok, unique_dir};

type Send = fn(&mut TcpStream, &str) -> Vec<PgMessage>;

const LEVELS: [&str; 2] = ["BEGIN", "BEGIN ISOLATION LEVEL REPEATABLE READ"];

/// `a` runs `sql` by `send`, and it waits until `holder` commits; the notices
/// it raised.
fn runs_once_free(a: &mut TcpStream, send: Send, sql: &str, holder: &mut TcpStream) -> Vec<String> {
    let (done, finished) = mpsc::channel();
    let answer = std::thread::scope(|scope| {
        scope.spawn(move || done.send(send(a, sql)).unwrap());
        let early = finished.recv_timeout(Duration::from_millis(500));
        ok(holder, "COMMIT");
        assert!(early.is_err(), "{sql} did not wait");
        finished.recv_timeout(Duration::from_secs(20)).expect(sql)
    });
    let texts = |ty: u8| -> Vec<String> {
        (answer.iter().filter(|m| m.ty == ty))
            .filter_map(|m| field(&m.body, b'M'))
            .collect()
    };
    assert_eq!(texts(b'E'), [""; 0], "{sql}");
    texts(b'N')
}

#[test]
fn rows_of_others_stay_in_a_table_it_changed_before_it_waited() {
    for level in LEVELS {
        let dir = unique_dir();
        let (child, mut a) = start(&dir);
        for sql in ["CREATE TABLE t (i int)", "CREATE TABLE u (i int)"] {
            ok(&mut a, sql);
        }
        ok(&mut a, level);
        ok(&mut a, "CREATE TABLE z (i int)");
        ok(&mut reconnect(&dir), "INSERT INTO t VALUES (1)");
        let mut c = reconnect(&dir);
        ok(&mut c, "BEGIN");
        ok(&mut c, "LOCK TABLE u IN SHARE MODE");
        let twice = "DO $$ BEGIN ALTER TABLE t ADD COLUMN w int; \
                     ALTER TABLE u ADD COLUMN w int; END $$";
        runs_once_free(&mut a, query, twice, &mut c);
        ok(&mut a, "COMMIT");
        let mut child = across_restarts(&dir, child, |s| {
            assert_eq!(ok(s, "SELECT i, w FROM t"), ["1|NULL"], "{level}");
            assert_eq!(ok(s, "SELECT i, w FROM u"), [""; 0], "{level}");
        });
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

#[test]
fn a_setting_a_role_and_a_notice_are_made_once() {
    for level in LEVELS {
        let dir = unique_dir();
        let (child, mut a) = start(&dir);
        ok(&mut a, "CREATE TABLE u (i int)");
        ok(&mut a, level);
        let mut c = reconnect(&dir);
        ok(&mut c, "BEGIN");
        ok(&mut c, "LOCK TABLE u IN SHARE MODE");
        let body = "DO $$ BEGIN \
            PERFORM set_config('x.n', (coalesce(nullif(current_setting('x.n', true), ''), '0')\
            ::int + 1)::text, false); RAISE NOTICE 'said'; \
            CREATE ROLE once; ALTER TABLE u ADD COLUMN w int; END $$";
        let said = runs_once_free(&mut a, extended, body, &mut c);
        assert_eq!(said, ["said"], "{level}");
        assert_eq!(told(&extended(&mut a, "SELECT 1")), [""; 0], "{level}");
        assert_eq!(
            ok(&mut a, "SELECT current_setting('x.n')"),
            ["1"],
            "{level}"
        );
        ok(&mut a, "COMMIT");
        assert_eq!(
            ok(&mut a, "SELECT current_setting('x.n')"),
            ["1"],
            "{level}"
        );
        let mut child = across_restarts(&dir, child, |s| {
            let there = "SELECT count(*) FROM pg_roles WHERE rolname = 'once'";
            assert_eq!(ok(s, there), ["1"], "{level}");
        });
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

#[test]
fn a_notice_of_a_statement_that_gave_up_waiting_is_sent() {
    let dir = unique_dir();
    let (mut child, mut a) = start(&dir);
    ok(&mut a, "CREATE TABLE u (i int)");
    let mut c = reconnect(&dir);
    ok(&mut c, "BEGIN");
    ok(&mut c, "LOCK TABLE u IN SHARE MODE");
    ok(&mut a, "SET lock_timeout = '200ms'");
    let body = "DO $$ BEGIN RAISE NOTICE 'said'; ALTER TABLE u ADD COLUMN w int; END $$";
    for send in [query, extended] {
        for start in ["SELECT 1", "BEGIN"] {
            ok(&mut a, start);
            let said: Vec<_> = (send(&mut a, body).iter())
                .filter(|m| matches!(m.ty, b'N' | b'E'))
                .map(|m| (m.ty, field(&m.body, b'M').unwrap()))
                .collect();
            let gave_up = "canceling statement due to lock timeout";
            let expected = [(b'N', "said".into()), (b'E', gave_up.into())];
            assert_eq!(said, expected, "{start}");
            nothing_is_left(&mut a, start);
        }
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The notices and the error of `answer`, in order.
fn told(answer: &[PgMessage]) -> Vec<String> {
    (answer.iter().filter(|m| matches!(m.ty, b'N' | b'E')))
        .filter_map(|m| field(&m.body, b'M'))
        .collect()
}

const SAY: &str = "CREATE FUNCTION say(t text) RETURNS int LANGUAGE plpgsql AS \
                   $$ BEGIN RAISE NOTICE '%', t; RETURN 1; END $$";
const GAVE_UP: &str = "canceling statement due to lock timeout";

/// `UPDATE pg_settings` runs a SELECT of its own; the parser and that SELECT
/// raise a notice each before the wait fails.
#[test]
fn notices_of_a_statement_run_inside_one_that_gave_up_waiting_are_sent() {
    let dir = unique_dir();
    let (mut child, mut a) = start(&dir);
    ok(&mut a, SAY);
    let mut holder = reconnect(&dir);
    ok(&mut holder, "SELECT pg_advisory_lock(7)");
    ok(&mut a, "SET lock_timeout = '300ms'");
    let long = "a".repeat(64);
    let cut = format!(
        "identifier \"{long}\" will be truncated to \"{}\"",
        &long[..63]
    );
    let update = |alias: &str, says: &str| {
        format!(
            "UPDATE pg_settings{alias} SET setting = '64MB' WHERE name = 'work_mem' \
             AND {says}pg_advisory_lock(7) IS NULL"
        )
    };
    let alias = format!(" AS {long}");
    let (w, before) = ("w".to_string(), "before the wait".to_string());
    for (sql, notices) in [
        (update(&alias, ""), vec![cut.clone()]),
        (update(&alias, "say('w') = 1 AND "), vec![cut, w.clone()]),
        (update("", "say('w') = 1 AND "), vec![w]),
        (
            "SELECT say('before the wait') + (pg_advisory_lock(7) IS NULL)::int".to_string(),
            vec![before.clone()],
        ),
        (
            "DO $$ BEGIN RAISE NOTICE 'before the wait'; PERFORM pg_advisory_lock(7); END $$"
                .to_string(),
            vec![before],
        ),
    ] {
        let expected: Vec<String> = notices.into_iter().chain([GAVE_UP.to_string()]).collect();
        let runs: [(Send, &str); 2] = if sql.starts_with("UPDATE") {
            [(query, "SELECT 1"), (query, "BEGIN")]
        } else {
            [(query, "SELECT 1"), (extended, "SELECT 1")]
        };
        for (send, start) in runs {
            ok(&mut a, start);
            assert_eq!(told(&send(&mut a, &sql)), expected, "{start}, {sql}");
            nothing_is_left(&mut a, &sql);
        }
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The statements after one that waited bring neither a notice nor an error
/// of it.
fn nothing_is_left(a: &mut TcpStream, of: &str) {
    // by the extended protocol first: a simple query empties the queue as it
    // begins, and what was left in it would not be seen
    let mut after = told(&extended(a, "ROLLBACK"));
    after.extend(told(&query(a, "SELECT 1")));
    let mut after = after
        .iter()
        .filter(|m| *m != "there is no transaction in progress");
    assert_eq!(after.next(), None, "{of}");
}

/// The wait fails the transaction block at once: what was raised before it
/// is sent, and not a second time.
#[test]
fn notices_of_a_wait_that_fails_its_block_are_sent() {
    let dir = unique_dir();
    let (mut child, mut a) = start(&dir);
    ok(&mut a, SAY);
    let mut holder = reconnect(&dir);
    ok(&mut holder, "SELECT pg_advisory_lock(7)");
    ok(&mut a, "SET lock_timeout = '300ms'");
    let select = "SELECT say('before the wait') + (pg_advisory_lock(7) IS NULL)::int";
    let block = "DO $$ BEGIN RAISE NOTICE 'before the wait'; PERFORM pg_advisory_lock(7); END $$";
    ok(&mut a, &format!("PREPARE p AS {select}"));
    for (send, sql) in [
        (query as Send, select),
        (extended, select),
        (extended, block),
        (query, "EXECUTE p"),
    ] {
        ok(&mut a, "BEGIN");
        let said = told(&send(&mut a, sql));
        // the notice once, then the error
        assert_eq!(said.len(), 2, "{said:?}, {sql}");
        assert_eq!(said[0], "before the wait", "{sql}");
        assert_ne!(said[1], said[0], "{sql}");
        nothing_is_left(&mut a, sql);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// What a body raised before it ran `UPDATE pg_settings` is sent.
#[test]
fn a_notice_before_a_statement_run_inside_is_sent() {
    let (mut child, mut a) = start(&unique_dir());
    let sql = "DO $$ BEGIN RAISE NOTICE 'a'; \
               UPDATE pg_settings SET setting = '64MB' WHERE name = 'work_mem'; END $$";
    for send in [query, extended] {
        assert_eq!(told(&send(&mut a, sql)), ["a"]);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A statement that waits for a table fails: cancelled, out of time, in a
/// deadlock. What it raised before is never sent twice, nor with a later
/// statement.
#[test]
fn notices_of_a_statement_that_fails_while_it_waits_are_not_sent_twice() {
    let dir = unique_dir();
    let (mut child, mut a) = start(&dir);
    ok(&mut a, "CREATE TABLE t (i int)");
    ok(&mut a, "CREATE TABLE u (i int)");
    let pid = ok(&mut a, "SELECT pg_backend_pid()")[0].clone();
    let body = "DO $$ BEGIN RAISE NOTICE 'said'; LOCK TABLE t; END $$";
    let mut other = reconnect(&dir);
    for send in [query as Send, extended] {
        for begin in ["SELECT 1", "BEGIN"] {
            for why in ["user request", "statement timeout"] {
                let mut holder = reconnect(&dir);
                ok(&mut holder, "BEGIN");
                ok(&mut holder, "LOCK TABLE t");
                let (timeout, cancels) = if why == "user request" {
                    ("0", true)
                } else {
                    ("300ms", false)
                };
                ok(&mut a, &format!("SET statement_timeout = '{timeout}'"));
                ok(&mut a, begin);
                let said = std::thread::scope(|scope| {
                    let run = scope.spawn(|| told(&send(&mut a, body)));
                    while cancels && !run.is_finished() {
                        std::thread::sleep(Duration::from_millis(400));
                        if !run.is_finished() {
                            ok(&mut other, &format!("SELECT pg_cancel_backend({pid})"));
                        }
                    }
                    run.join().unwrap()
                });
                let cancelled = format!("canceling statement due to {why}");
                // a run cancelled as it began has raised nothing yet
                let short = [cancelled.clone()];
                let long = ["said".to_string(), cancelled];
                assert!(said == short || said == long, "{begin}, {why}: {said:?}");
                nothing_is_left(&mut a, why);
                ok(&mut holder, "COMMIT");
            }
        }
        ok(&mut a, "SET statement_timeout = 0");
        ok(&mut other, "BEGIN");
        ok(&mut other, "LOCK TABLE t");
        ok(&mut a, "BEGIN");
        ok(&mut a, "LOCK TABLE u");
        // the one that began to wait first fails
        let waits = format!("SELECT wait_event FROM pg_stat_activity WHERE pid = {pid}");
        let mut watch = reconnect(&dir);
        let (said, seen) = std::thread::scope(|scope| {
            let run = scope.spawn(|| told(&send(&mut a, body)));
            let seen = wait_until(Duration::from_secs(20), || {
                ok(&mut watch, &waits) == ["relation"]
            });
            ok(&mut other, "LOCK TABLE u");
            (run.join().unwrap(), seen)
        });
        assert!(seen, "never seen waiting");
        assert_eq!(said, ["said", "deadlock detected"]);
        nothing_is_left(&mut a, "deadlock");
        ok(&mut other, "COMMIT");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The wait ends well: the statement's notices are sent once.
#[test]
fn notices_of_a_statement_that_waited_are_sent_once() {
    let dir = unique_dir();
    let (mut child, mut a) = start(&dir);
    ok(&mut a, SAY);
    ok(&mut a, "SET lock_timeout = 0");
    let select = "SELECT say('before the wait') + (pg_advisory_xact_lock(7) IS NULL)::int";
    let block =
        "DO $$ BEGIN RAISE NOTICE 'before the wait'; PERFORM pg_advisory_xact_lock(7); END $$";
    for (send, sql) in [(query as Send, select), (query, block), (extended, block)] {
        let mut holder = reconnect(&dir);
        ok(&mut holder, "BEGIN");
        ok(&mut holder, "SELECT pg_advisory_xact_lock(7)");
        let said = runs_once_free(&mut a, send, sql, &mut holder);
        assert_eq!(said, ["before the wait"], "{sql}");
        // nothing of it is left for a statement that fails after it
        assert_eq!(told(&send(&mut a, "SELECT 1 / 0")), ["division by zero"]);
    }
    ok(&mut a, "CREATE TABLE t (i int)");
    for (send, begin) in [
        (query as Send, "SELECT 1"),
        (query, "BEGIN"),
        (extended, "BEGIN"),
    ] {
        let mut holder = reconnect(&dir);
        ok(&mut holder, "BEGIN");
        ok(&mut holder, "LOCK TABLE t");
        ok(&mut a, begin);
        let body = "DO $$ BEGIN RAISE NOTICE 'said'; LOCK TABLE t; END $$";
        let said = runs_once_free(&mut a, send, body, &mut holder);
        assert_eq!(said, ["said"], "{begin}");
        nothing_is_left(&mut a, begin);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
