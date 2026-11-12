//! 9.2.0 — a write bound through the extended protocol runs as PostgreSQL
//! 18.6 runs it. Such a write is executed, and logged, as the text its
//! bound statement prints, and that text dropped parts of it: ONLY, so
//! `DELETE FROM ONLY par` also deleted the inheriting table's rows; WITH;
//! OVERRIDING SYSTEM VALUE; a target's alias; a `public.` the search path
//! would otherwise reinterpret; and an `UPDATE … FROM` whose unqualified
//! names the engine resolves against the sources the text no longer
//! carried. Every write below is bound with parameters, and the tables
//! read as PostgreSQL's do, also after a crash. Expected rows are
//! PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::common;
use crate::e2e_pg_extended::{
    read_until_ready, send_bind_text, send_execute, send_parse, send_query, send_sync,
};

fn bound(s: &mut TcpStream, sql: &str, params: &[&str]) {
    send_parse(s, "", sql);
    send_bind_text(s, "", "", params);
    send_execute(s, "");
    send_sync(s);
    let msgs = read_until_ready(s);
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        panic!("{sql}: {}", String::from_utf8_lossy(&e.body));
    }
}

fn simple(s: &mut TcpStream, sql: &str) -> Vec<String> {
    send_query(s, sql);
    let msgs = read_until_ready(s);
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        panic!("{sql}: {}", String::from_utf8_lossy(&e.body));
    }
    msgs.iter()
        .filter(|m| m.ty == b'D')
        .map(|d| {
            let n = u16::from_be_bytes([d.body[0], d.body[1]]) as usize;
            let (mut at, mut cols) = (2, Vec::new());
            for _ in 0..n {
                let len = i32::from_be_bytes(d.body[at..at + 4].try_into().unwrap()) as usize;
                cols.push(String::from_utf8_lossy(&d.body[at + 4..at + 4 + len]).into_owned());
                at += 4 + len;
            }
            cols.join("|")
        })
        .collect()
}

const SETUP: &[&str] = &[
    "CREATE TABLE log1 (id int DEFAULT 7, note text DEFAULT 'd')",
    "CREATE TABLE par (a int)",
    "CREATE TABLE chi (c int) INHERITS (par)",
    "CREATE TABLE idt (id int GENERATED ALWAYS AS IDENTITY, v int)",
    "CREATE TABLE t (a int PRIMARY KEY, b int)",
    "CREATE TABLE u (x int, y int, z int)",
    "CREATE SCHEMA sa",
    "CREATE TABLE sa.t (a int PRIMARY KEY, b int)",
    "INSERT INTO par VALUES (1), (2)",
    "INSERT INTO chi VALUES (1, 10), (2, 20)",
    "INSERT INTO t VALUES (1, 1), (2, 2), (3, 3)",
    "INSERT INTO u VALUES (100, 1, 7), (200, 2, 8)",
];

const WRITES: &[(&str, &[&str])] = &[
    (
        "INSERT INTO idt OVERRIDING SYSTEM VALUE VALUES ($1, $2)",
        &["100", "5"],
    ),
    ("DELETE FROM ONLY par WHERE a = $1", &["1"]),
    ("UPDATE ONLY par SET a = a + 100 WHERE a = $1", &["2"]),
    (
        "WITH w AS (INSERT INTO log1 VALUES ($1, 'cte') RETURNING id) \
         INSERT INTO log1 SELECT id + 1, 'outer' FROM w",
        &["40"],
    ),
    ("UPDATE t SET b = x FROM u WHERE a = y AND z = $1", &["7"]),
    ("UPDATE t AS q SET b = q.b + $1 WHERE q.a = 3", &["1000"]),
    ("DELETE FROM t USING u WHERE a = y AND z = $1", &["8"]),
    (
        "INSERT INTO t AS q VALUES ($1, $2) ON CONFLICT (a) DO UPDATE SET b = q.b + excluded.b",
        &["3", "5"],
    ),
];

const READS: &[(&str, &[&str])] = &[
    ("SELECT * FROM log1 ORDER BY id", &["40|cte", "41|outer"]),
    ("SELECT * FROM idt", &["100|5"]),
    ("SELECT a FROM par ORDER BY a", &["1", "2", "102"]),
    ("SELECT * FROM t ORDER BY a", &["1|100", "3|1008", "9|9"]),
    ("SELECT count(*) FROM sa.t", &["0"]),
];

#[test]
fn a_bound_write_runs_as_postgresql_runs_it() {
    let dir = common::tmp_base().join(format!("spg-e2e-bound-writes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let spawn = || {
        common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .with_pgwire()
            .spawn()
    };
    let (raw, addrs) = spawn();
    let child = common::ChildGuard(raw);
    let mut s = crate::e2e_pg_extended::open(addrs.pgwire.as_ref().unwrap());
    for sql in SETUP {
        simple(&mut s, sql);
    }
    for (sql, params) in WRITES {
        bound(&mut s, sql, params);
    }
    // a qualified target under a path that would reinterpret it
    simple(&mut s, "SET search_path = sa, public");
    bound(&mut s, "INSERT INTO public.t VALUES ($1, $2)", &["9", "9"]);
    simple(&mut s, "RESET search_path");
    for (sql, want) in READS {
        assert_eq!(simple(&mut s, sql), *want, "{sql}");
    }
    // a crash: what was logged replays to the same tables
    drop(s);
    drop(child);
    let (raw, addrs) = spawn();
    let _child = common::ChildGuard(raw);
    let mut s = crate::e2e_pg_extended::open(addrs.pgwire.as_ref().unwrap());
    for (sql, want) in READS {
        assert_eq!(simple(&mut s, sql), *want, "{sql} after a crash");
    }
}

/// A rule's commands are kept as the same text: `DO ALSO INSERT … DEFAULT
/// VALUES` was kept as `INSERT INTO log1 () VALUES ()`, which does not
/// parse, so every INSERT into the rule's table failed.
#[test]
fn a_rule_runs_its_commands_as_written() {
    let dir = common::tmp_base().join(format!("spg-e2e-rule-text-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let spawn = || {
        common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .with_pgwire()
            .spawn()
    };
    let (raw, addrs) = spawn();
    let child = common::ChildGuard(raw);
    let mut s = crate::e2e_pg_extended::open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE src (a int, b int)",
        "CREATE TABLE log1 (id int DEFAULT 7, note text DEFAULT 'd')",
        "CREATE TABLE par (a int)",
        "CREATE TABLE chi (c int) INHERITS (par)",
        "CREATE TABLE idt (id int GENERATED ALWAYS AS IDENTITY, v int)",
        "CREATE RULE r1 AS ON INSERT TO src DO ALSO INSERT INTO log1 DEFAULT VALUES",
        "CREATE RULE r2 AS ON UPDATE TO src DO ALSO DELETE FROM ONLY par WHERE a = new.a",
        "CREATE RULE r4 AS ON INSERT TO src WHERE new.a > 100 DO ALSO \
         INSERT INTO idt OVERRIDING SYSTEM VALUE VALUES (new.a, new.b)",
        "INSERT INTO par VALUES (5)",
        "INSERT INTO chi VALUES (5, 50)",
        "INSERT INTO src VALUES (1, 1), (200, 2)",
        "UPDATE src SET a = 5 WHERE a = 1",
    ] {
        simple(&mut s, sql);
    }
    assert_eq!(simple(&mut s, "SELECT * FROM log1"), ["7|d", "7|d"]);
    assert_eq!(simple(&mut s, "SELECT a FROM par"), ["5"]);
    assert_eq!(simple(&mut s, "SELECT * FROM idt"), ["200|2"]);
    drop(s);
    drop(child);
    let (raw, addrs) = spawn();
    let _child = common::ChildGuard(raw);
    let mut s = crate::e2e_pg_extended::open(addrs.pgwire.as_ref().unwrap());
    simple(&mut s, "INSERT INTO src VALUES (2, 1)");
    assert_eq!(
        simple(&mut s, "SELECT count(*) FROM log1"),
        ["3"],
        "after a restart"
    );
}

/// A rule's UPDATE … FROM / DELETE … USING reads OLD and NEW where the
/// statement put them, the sources and the subqueries the parser lowers
/// them into included. SPG left an OLD inside a subquery unbound, so the
/// rule's table refused every DELETE with `missing FROM-clause entry for
/// table "old"`. Expected rows are PostgreSQL 18.6's.
#[test]
fn a_rule_binds_old_and_new_in_its_sources() {
    let dir = common::tmp_base().join(format!("spg-e2e-rule-sources-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = crate::e2e_pg_extended::open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE src (a int, b int)",
        "CREATE TABLE upd (k int, v int)",
        "CREATE TABLE upd2 (k int, v int)",
        "CREATE TABLE ref (kk int, w int)",
        "CREATE TABLE log2 (k int)",
        "INSERT INTO upd VALUES (1, 0), (2, 0)",
        "INSERT INTO upd2 VALUES (1, 0), (2, 0)",
        "INSERT INTO ref VALUES (1, 10), (2, 20)",
        "INSERT INTO log2 VALUES (1), (2), (3)",
        "CREATE RULE r5 AS ON DELETE TO src DO ALSO \
         UPDATE upd SET v = w FROM ref WHERE k = kk AND kk = old.a",
        "CREATE RULE r6 AS ON UPDATE TO src DO ALSO \
         DELETE FROM log2 USING ref WHERE log2.k = ref.kk AND ref.kk = old.a",
        "CREATE RULE r7 AS ON INSERT TO src DO ALSO \
         UPDATE upd2 SET v = ref.w + 1 FROM ref WHERE upd2.k = ref.kk AND ref.kk = new.a",
        "INSERT INTO src VALUES (1, 1), (2, 2)",
        "DELETE FROM src WHERE a = 2",
        "UPDATE src SET b = 9 WHERE a = 1",
    ] {
        simple(&mut s, sql);
    }
    assert_eq!(
        simple(&mut s, "SELECT * FROM upd ORDER BY k"),
        ["1|0", "2|20"]
    );
    assert_eq!(
        simple(&mut s, "SELECT * FROM upd2 ORDER BY k"),
        ["1|11", "2|21"]
    );
    assert_eq!(simple(&mut s, "SELECT * FROM log2 ORDER BY k"), ["2", "3"]);
}
