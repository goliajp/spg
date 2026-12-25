//! 9.2.0 — a WITH query that changes rows below the statement's own WITH
//! list is refused at its name over the simple and the extended protocol, at
//! the message PostgreSQL 18.6 refuses it at (0A000); a MySQL session answers
//! MySQL 9.7.2's syntax error at the verb. A log written before the
//! refusal, which holds such statements, replays to the same rows.

use std::path::Path;

use crate::e2e_comments_920::copy_dir;
use crate::e2e_deferred_parse_refusals_920::extended;
use crate::e2e_drop_column_920::{err, one};
use crate::e2e_error_position_900::run;
use crate::e2e_error_position_gaps_920::{Case, differences, server};
use crate::e2e_mysqlwire_query::{
    auth_open_mode, err_parts, exec_ok, query_scalar, read_packet, send_query, spawn,
};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};
use crate::e2e_wal_quarantine_visible_920::start_logged;

const TOP: &str = "WITH clause containing a data-modifying statement must be at the top level";

/// `^` stands before the name PostgreSQL's caret is under.
const REFUSED: &[&str] = &[
    "WITH w AS (WITH ^i AS (UPDATE t SET n = 0) SELECT 1) SELECT 1",
    "WITH w AS (WITH ^i AS (UPDATE t SET n = 0) INSERT INTO t2 VALUES (9)) SELECT 1",
    "WITH w AS (WITH ^i AS (DELETE FROM t) INSERT INTO t2 VALUES (9)) DELETE FROM t2",
    "WITH w AS (WITH i AS (SELECT 1), ^j(a) AS MATERIALIZED (DELETE FROM t RETURNING id) \
     DELETE FROM t2) SELECT 1",
    "WITH w AS (WITH i AS (WITH ^j AS (DELETE FROM t) SELECT 1) DELETE FROM t2) SELECT 1",
    "WITH w AS (WITH ^i AS (WITH j AS (SELECT 1) DELETE FROM t) SELECT 1) SELECT 1",
    "SELECT * FROM (WITH d AS (WITH ^e AS (DELETE FROM t RETURNING id) \
     DELETE FROM t2 RETURNING id) SELECT id FROM d) x",
    "CREATE SCHEMA s1 CREATE VIEW v1 AS SELECT * FROM (WITH ^d AS (DELETE FROM t RETURNING id) \
     SELECT id FROM d) x",
    "CREATE VIEW v1 AS SELECT * FROM (WITH ^d AS (DELETE FROM t RETURNING id) \
     SELECT id FROM d) x",
    "WITH w AS (INSERT INTO t2 VALUES (9)), v AS (WITH ^i AS (DELETE FROM t) \
     DELETE FROM t2) SELECT 1",
    "WITH c AS (DELETE FROM t2 RETURNING id) INSERT INTO t (id) \
     WITH ^d AS (DELETE FROM t2 RETURNING id) SELECT id FROM d",
    "INSERT INTO t2 (id) WITH ^d AS (DELETE FROM t RETURNING id) SELECT id FROM d",
    "SELECT * FROM t2 WHERE false AND EXISTS (WITH ^d AS (DELETE FROM t) SELECT 1)",
    "EXPLAIN (COSTS OFF) WITH w AS (WITH ^i AS (DELETE FROM t) DELETE FROM t2) SELECT 1",
    "PREPARE q1 AS WITH w AS (WITH ^i AS (DELETE FROM t) DELETE FROM t2) SELECT 1",
    "DECLARE c1 CURSOR FOR SELECT * FROM (WITH ^d AS (DELETE FROM t RETURNING id) \
     SELECT id FROM d) x",
    "CREATE RULE r1 AS ON INSERT TO t DO ALSO WITH w AS (WITH ^i AS (DELETE FROM t2) \
     DELETE FROM t2) DELETE FROM t2",
    "CREATE FUNCTION f1() RETURNS int LANGUAGE sql AS \
     'SELECT id FROM (WITH ^d AS (DELETE FROM t RETURNING id) SELECT id FROM d) x'",
    "CREATE FUNCTION f1() RETURNS int LANGUAGE sql \
     RETURN (WITH ^d AS (DELETE FROM t RETURNING id) SELECT id FROM d)",
];

/// Refused at no place, or not refused.
const OTHERS: &[(&str, &str)] = &[
    (
        "CREATE POLICY p1 ON t USING (id IN (WITH d AS (DELETE FROM t2 RETURNING id) \
         SELECT id FROM d))",
        "0A000",
    ),
    (
        "WITH w AS (DELETE FROM t RETURNING id) INSERT INTO t2 (id) SELECT id + 10 FROM w",
        "ok",
    ),
    ("EXPLAIN WITH w AS (DELETE FROM t) SELECT 1", "ok"),
];

#[test]
fn a_nested_write_is_refused_at_its_name() {
    let texts: Vec<String> = REFUSED.iter().map(|s| s.replace('^', "")).collect();
    let mut cases: Vec<Case<'_>> = REFUSED
        .iter()
        .zip(&texts)
        .map(|(marked, sql)| {
            let at = u32::try_from(marked.find('^').unwrap() + 1).unwrap();
            (
                sql.as_str(),
                &[] as &[&str],
                &[] as &[u32],
                "0A000",
                TOP,
                Some(at),
            )
        })
        .collect();
    cases.extend(OTHERS.iter().map(|&(sql, code)| {
        let text = if code == "ok" { "" } else { TOP };
        (sql, &[] as &[&str], &[] as &[u32], code, text, None)
    }));
    assert_eq!(differences(&cases), Vec::<String>::new());
}

/// The message PostgreSQL answers the refusal at: Parse for a query it
/// analyses there, Execute for a statement it only reads the grammar of.
#[test]
fn a_nested_write_is_refused_at_the_message_postgresql_refuses_it_at() {
    let (_guard, mut s) = server();
    let nested = "SELECT * FROM (WITH d AS (DELETE FROM t RETURNING id) SELECT id FROM d) x";
    let after = "SELECT * FROM nope, (WITH d AS (DELETE FROM t RETURNING id) SELECT id FROM d) x";
    let policy = "USING (id IN (WITH d AS (DELETE FROM t2 RETURNING id) SELECT id FROM d))";
    run(&mut s, "CREATE POLICY p0 ON t USING (true)");
    for (sql, phase, code) in [
        (nested.to_string(), "parse", "0A000"),
        (format!("INSERT INTO t2 (id) {nested}"), "parse", "0A000"),
        (format!("EXPLAIN {nested}"), "parse", "0A000"),
        (format!("DECLARE c1 CURSOR FOR {nested}"), "parse", "0A000"),
        (format!("CREATE TABLE c1 AS {nested}"), "parse", "0A000"),
        (
            format!("CREATE MATERIALIZED VIEW m1 AS {nested}"),
            "parse",
            "0A000",
        ),
        (after.to_string(), "parse", "42P01"),
        (format!("CREATE VIEW v1 AS {nested}"), "exec", "0A000"),
        (format!("CREATE VIEW v1 AS {after}"), "exec", "42P01"),
        (
            format!("CREATE SCHEMA s1 CREATE VIEW v1 AS {nested}"),
            "exec",
            "0A000",
        ),
        (format!("PREPARE q1 AS {nested}"), "exec", "0A000"),
        (
            format!("CREATE RULE r1 AS ON INSERT TO t DO ALSO INSERT INTO t2 (id) {nested}"),
            "exec",
            "0A000",
        ),
        (format!("CREATE POLICY p1 ON t {policy}"), "exec", "0A000"),
        (format!("ALTER POLICY p0 ON t {policy}"), "exec", "0A000"),
        (
            format!("CREATE FUNCTION f1() RETURNS int LANGUAGE sql AS '{nested}'"),
            "exec",
            "0A000",
        ),
    ] {
        let got = extended(&mut s, &sql);
        assert_eq!((got.0, got.1.as_str()), (phase, code), "{sql}");
    }
}

#[test]
fn a_copied_query_is_refused_and_leaves_the_rows() {
    let dir = unique_dir();
    let (_guard, addr, _) = start_logged(&dir, &dir.join("server.log"), &[]);
    let mut s = connect(&addr);
    ok(&mut s, "CREATE TABLE t (a int)");
    ok(&mut s, "INSERT INTO t VALUES (1)");
    let sql = "COPY (WITH w AS (WITH i AS (DELETE FROM t) INSERT INTO t VALUES (2) RETURNING a) \
               SELECT a FROM w) TO STDOUT";
    assert_eq!(err(&mut s, sql), format!("0A000 {TOP}"));
    assert_eq!(one(&mut s, "SELECT a FROM t"), "1");
    // a file is written by the server from the query it parsed itself
    let file = dir.join("copied.txt");
    let to_file = format!("TO '{}'", file.display());
    assert_eq!(
        err(&mut s, &sql.replace("TO STDOUT", &to_file)),
        format!("0A000 {TOP}")
    );
    assert!(!file.exists());
    assert_eq!(one(&mut s, "SELECT a FROM t"), "1");
    ok(
        &mut s,
        &format!("COPY (WITH w AS (DELETE FROM t RETURNING a) SELECT a FROM w) {to_file}"),
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "1\n");
}

/// A FROM name given twice in the query of a COPY to a file and in a view
/// inside CREATE SCHEMA; two relations of one bare name are read apart.
#[test]
fn a_copied_query_and_a_schemas_view_refuse_a_name_given_twice() {
    let dir = unique_dir();
    let (_guard, addr, _) = start_logged(&dir, &dir.join("server.log"), &[]);
    let mut s = connect(&addr);
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE TABLE u (a int)",
        "CREATE SCHEMA s2",
        "CREATE TABLE s2.t (a int)",
        "INSERT INTO t VALUES (1)",
        "INSERT INTO s2.t VALUES (1)",
    ] {
        ok(&mut s, sql);
    }
    let file = dir.join("copied.txt");
    let to_file = format!("TO '{}'", file.display());
    assert_eq!(
        err(&mut s, &format!("COPY (SELECT 1 FROM t, t) {to_file}")),
        "42712 table name \"t\" specified more than once"
    );
    assert!(!file.exists());
    ok(&mut s, &format!("COPY (SELECT 1 FROM t, s2.t) {to_file}"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "1\n");
    assert_eq!(
        err(
            &mut s,
            "CREATE SCHEMA d1 CREATE VIEW v AS SELECT 1 AS c FROM t x, u x"
        ),
        "42712 table name \"x\" specified more than once"
    );
    ok(
        &mut s,
        "CREATE SCHEMA c2 CREATE TABLE t (a int) \
         CREATE VIEW v AS SELECT 1 AS c FROM t, public.t",
    );
    ok(&mut s, "INSERT INTO c2.t VALUES (1)");
    assert_eq!(one(&mut s, "SELECT c FROM c2.v"), "1");
}

#[test]
fn a_mysql_session_answers_a_syntax_error_at_the_verb() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create table t (a int)");
    exec_ok(&mut s, "create table u (a int)");
    exec_ok(&mut s, "insert into t values (1)");
    for (sql, near) in [
        (
            "with w as (with i as (update t set a = 0) insert into u values (1)) select 1",
            "update t set a = 0) insert into u values (1)) select 1",
        ),
        (
            "select * from (with d as (delete from t) select 1) x",
            "delete from t) select 1) x",
        ),
        (
            "insert into u with d as (delete from t) select 1",
            "delete from t) select 1",
        ),
        (
            "with w as (with i as (delete from nope) select 1) select 1",
            "delete from nope) select 1) select 1",
        ),
        (
            "with w as (with i as (delete from public.nope) select 1) select 1",
            "delete from public.nope) select 1) select 1",
        ),
    ] {
        send_query(&mut s, sql);
        let (_, error) = read_packet(&mut s);
        let (code, state, message) = err_parts(&error);
        assert_eq!((code, state.as_str()), (1064, "42000"), "{sql}: {message}");
        assert!(
            message.ends_with(&format!("near '{near}' at line 1")),
            "{sql}: {message}"
        );
    }
    assert_eq!(query_scalar(&mut s, "select a from t"), "1");
    assert_eq!(query_scalar(&mut s, "select count(*) from u"), "0");
}

// `nested-with-write` is what the server of an earlier 9.2.0 build left
// after SIGKILL, before any checkpoint, on tables without a key:
//   CREATE TABLE t (a int);  CREATE TABLE u (a int)
//   INSERT INTO t VALUES (1), (2), (3)
//   three statements with an UPDATE, an INSERT or a DELETE of `t` in the
//   WITH list of a WITH query's INSERT or UPDATE of `u`
//   f() in PL/pgSQL and g() in SQL, whose bodies hold such a statement
//   SELECT f()
//   CREATE TABLE r (a int);  a rule on INSERT TO r with such an action
//   INSERT INTO r VALUES (1)
//   a transaction of two such statements around ALTER TABLE r ADD b int
#[test]
fn a_log_that_holds_nested_writes_replays_to_the_same_rows() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/nested-with-write/wal");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let sums = "SELECT string_agg(a::text, ',' ORDER BY a) FROM";
    for round in ["replayed", "restarted"] {
        let log = dir.join(format!("{round}.log"));
        let (guard, addr, _) = start_logged(&dir, &log, &[]);
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(!text.contains("QUARANTINED"), "{round}: {text}");
        assert!(
            text.contains("WAL recovery quarantined 0 record(s)"),
            "{round}: {text}"
        );
        let mut s = connect(&addr);
        assert_eq!(one(&mut s, &format!("{sums} t")), "4,9,12,13,13", "{round}");
        assert_eq!(
            one(&mut s, &format!("{sums} u")),
            "2,6,7,9,10,13,14,15,16",
            "{round}"
        );
        // the routines are there; a client's call is refused
        assert_eq!(err(&mut s, "SELECT f()"), format!("0A000 {TOP}"), "{round}");
        // PostgreSQL refuses g() too, and writes the row of h(): the
        // statement around a body's single output item is not evaluated yet
        ok(
            &mut s,
            "CREATE OR REPLACE FUNCTION h() RETURNS int LANGUAGE sql AS \
             'WITH i AS (INSERT INTO t VALUES (1)) SELECT 1'",
        );
        for call in ["SELECT g()", "SELECT h()"] {
            assert_eq!(one(&mut s, call), "1", "{round}: {call}");
        }
        // and so is the rule a client's statement fires
        let fire = "INSERT INTO r VALUES (2)";
        assert_eq!(err(&mut s, fire), format!("0A000 {TOP}"), "{round}");
        assert_eq!(one(&mut s, "SELECT count(*) FROM r"), "1", "{round}");
        assert_eq!(one(&mut s, &format!("{sums} t")), "4,9,12,13,13", "{round}");
        assert_eq!(
            one(&mut s, &format!("{sums} u")),
            "2,6,7,9,10,13,14,15,16",
            "{round}"
        );
        drop(guard);
    }
}
