//! Errors whose SQLSTATE, message or position differed from PostgreSQL
//! 18.6, measured over the wire with the simple protocol and with Parse,
//! Bind and Execute, in autocommit and inside a transaction block.

use std::net::TcpStream;

use crate::common;
use crate::e2e_error_position_900::{
    PgMessage, field, open, query, read_until_ready, run, send_msg,
};

pub(crate) fn server() -> (common::ChildGuard, TcpStream) {
    let dir = common::tmp_base().join(format!("spg-e2e-posgaps-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .arg("-")
        .arg_path(&dir.join("spg.wal"))
        .with_pgwire()
        .spawn();
    let guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(
        &mut s,
        "CREATE TABLE t (id int PRIMARY KEY, n int, s varchar(3), a text, d date)",
    );
    run(&mut s, "INSERT INTO t VALUES (1, 1, 'x', 'a')");
    run(&mut s, "CREATE TABLE t2 (id int PRIMARY KEY, n int)");
    run(&mut s, "INSERT INTO t2 VALUES (1, 5), (2, 6)");
    run(&mut s, "CREATE TABLE \"表\" (n int)");
    (guard, s)
}

/// `sql` parsed with the parameter types `oids`, bound with `params` as
/// text and executed under one Sync.
fn bound(s: &mut TcpStream, sql: &str, params: &[&str], oids: &[u32]) -> Vec<PgMessage> {
    let mut parse = format!("\0{sql}\0").into_bytes();
    parse.extend_from_slice(&u16::try_from(oids.len()).unwrap().to_be_bytes());
    for o in oids {
        parse.extend_from_slice(&o.to_be_bytes());
    }
    send_msg(s, b'P', &parse);
    let mut bind = b"\0\0\0\0".to_vec();
    bind.extend_from_slice(&u16::try_from(params.len()).unwrap().to_be_bytes());
    for p in params {
        bind.extend_from_slice(&u32::try_from(p.len()).unwrap().to_be_bytes());
        bind.extend_from_slice(p.as_bytes());
    }
    bind.extend_from_slice(b"\0\0");
    send_msg(s, b'B', &bind);
    send_msg(s, b'E', b"\0\0\0\0\0");
    send_msg(s, b'S', &[]);
    read_until_ready(s)
}

/// The first error's `SQLSTATE @position: message`, or `ok`.
fn answer(msgs: &[PgMessage]) -> String {
    msgs.iter().find(|m| m.ty == b'E').map_or_else(
        || "ok".to_string(),
        |e| {
            let p = field(&e.body, b'P').map(|p| p.parse::<u32>().unwrap());
            let m = field(&e.body, b'M').unwrap_or_default();
            format!("{} @{p:?}: {m}", field(&e.body, b'C').unwrap_or_default())
        },
    )
}

/// A statement, its parameters as text, their types, and PostgreSQL's
/// SQLSTATE, message and position (`None` when it sends none).
pub(crate) type Case<'a> = (
    &'a str,
    &'a [&'a str],
    &'a [u32],
    &'a str,
    &'a str,
    Option<u32>,
);

/// Each case's answer that differs from PostgreSQL's: over the simple
/// protocol (cases with no parameters) and bound, in autocommit and in a
/// transaction block; every attempt is rolled back or fails.
pub(crate) fn differences(cases: &[Case<'_>]) -> Vec<String> {
    let (_guard, mut s) = server();
    let mut wrong = Vec::new();
    for &(sql, params, oids, code, message, position) in cases {
        let want = if code == "ok" {
            "ok".to_string()
        } else {
            format!("{code} @{position:?}: {message}")
        };
        let mut got = Vec::new();
        if params.is_empty() {
            run(&mut s, "BEGIN");
            got.push(("simple", answer(&query(&mut s, sql))));
            run(&mut s, "ROLLBACK");
        }
        run(&mut s, "BEGIN");
        got.push((
            "in a transaction",
            answer(&bound(&mut s, sql, params, oids)),
        ));
        run(&mut s, "ROLLBACK");
        if code != "ok" {
            got.push(("autocommit", answer(&bound(&mut s, sql, params, oids))));
        }
        for (how, got) in got {
            if got != want {
                wrong.push(format!(
                    "{how} {sql:?} {params:?}: {got}, PostgreSQL {want}"
                ));
            }
        }
    }
    wrong
}

const NOPE: &str = "column \"nope\" does not exist";

/// A bare column of an ON CONFLICT target is reported at the target's
/// parenthesis.
#[test]
fn a_missing_conflict_target_column_is_at_the_target() {
    let cases: [Case<'_>; 7] = [
        (
            "INSERT INTO t (id, n) VALUES (5, 1) ON CONFLICT (nope) DO NOTHING",
            &[],
            &[],
            "42703",
            NOPE,
            Some(49),
        ),
        (
            "INSERT INTO t (id, n) VALUES (5, 1) ON CONFLICT (id, nope) DO NOTHING",
            &[],
            &[],
            "42703",
            NOPE,
            Some(49),
        ),
        (
            "INSERT INTO t (id, n) VALUES (5, 1) ON CONFLICT ( \"nope\" COLLATE \"C\") DO NOTHING",
            &[],
            &[],
            "42703",
            NOPE,
            Some(49),
        ),
        (
            "INSERT INTO t AS x (id, n) VALUES (5, 1) ON CONFLICT (nope) DO UPDATE SET n = 2",
            &[],
            &[],
            "42703",
            NOPE,
            Some(54),
        ),
        (
            "INSERT INTO \"表\" (n) VALUES (1) ON CONFLICT (nope) DO NOTHING",
            &[],
            &[],
            "42703",
            NOPE,
            Some(44),
        ),
        (
            "  INSERT INTO t (id, n) SELECT 5, 1 ON CONFLICT (nope) DO NOTHING",
            &[],
            &[],
            "42703",
            NOPE,
            Some(49),
        ),
        (
            "INSERT INTO t (id, n) VALUES ($1, 1) ON CONFLICT (nope) DO NOTHING",
            &["5"],
            &[],
            "42703",
            NOPE,
            Some(50),
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

/// A column an expression element or the WHERE of an ON CONFLICT target
/// names that does not exist is reported at the column, and a constraint
/// ON CONSTRAINT names that does not exist with 42704 and no position.
#[test]
fn a_missing_name_inside_a_conflict_target_is_reported() {
    let at = |sql, message, pos| -> Case<'_> { (sql, &[], &[], "42703", message, Some(pos)) };
    let head = "INSERT INTO t (id, n) VALUES (5, 1) ON CONFLICT";
    let sqls = [
        format!("{head} ((nope + 1)) DO NOTHING"),
        format!("{head} (lower(nope)) DO NOTHING"),
        format!("{head} (id) WHERE nope > 0 DO NOTHING"),
        format!("{head} (id) WHERE t.nope > 0 DO NOTHING"),
        format!("{head} ((n + 1)) WHERE nope DO NOTHING"),
        format!("{head} ON CONSTRAINT nope DO NOTHING"),
    ];
    let missing = "constraint \"nope\" for table \"t\" does not exist";
    let cases: [Case<'_>; 7] = [
        at(&sqls[0], NOPE, 51),
        at(&sqls[1], NOPE, 56),
        at(&sqls[2], NOPE, 60),
        at(&sqls[3], "column t.nope does not exist", 60),
        at(&sqls[4], NOPE, 65),
        (&sqls[5], &[], &[], "42704", missing, None),
        (
            "INSERT INTO t AS x (id, n) VALUES (5, 1) ON CONFLICT ((x.nope + 1)) DO NOTHING",
            &[],
            &[],
            "42703",
            "column x.nope does not exist",
            Some(56),
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

const ABC: &str = "invalid input syntax for type integer: \"abc\"";

/// A partial index's predicate is analysed when the index is made, rows
/// or none, and a row it cannot be computed for fails with the
/// evaluator's own message.
#[test]
fn a_partial_index_predicate_is_analysed_at_create() {
    let cases: [Case<'_>; 7] = [
        (
            "CREATE UNIQUE INDEX ui ON t (id) WHERE n > 'abc'",
            &[],
            &[],
            "22P02",
            ABC,
            Some(44),
        ),
        (
            "CREATE INDEX ix2 ON t (id) WHERE n > 'abc'",
            &[],
            &[],
            "22P02",
            ABC,
            Some(38),
        ),
        (
            "CREATE INDEX ix2 ON t (id) WHERE a > 1",
            &[],
            &[],
            "42883",
            "operator does not exist: text > integer",
            Some(36),
        ),
        (
            "CREATE INDEX ix2 ON t (id) WHERE d > 'not a date'",
            &[],
            &[],
            "22007",
            "invalid input syntax for type date: \"not a date\"",
            Some(38),
        ),
        (
            "CREATE INDEX ix2 ON t (id) WHERE n",
            &[],
            &[],
            "42804",
            "argument of WHERE must be type boolean, not type integer",
            Some(34),
        ),
        (
            "CREATE UNIQUE INDEX ui ON t (id) WHERE 1 / (n - 1) > 0",
            &[],
            &[],
            "22012",
            "division by zero",
            None,
        ),
        (
            "CREATE UNIQUE INDEX ui ON t (id) WHERE n > 0 AND a = 'x'",
            &[],
            &[],
            "ok",
            "",
            None,
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}
