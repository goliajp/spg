//! The tables a statement makes for its own run (a WITH query's rows, a
//! MERGE's unmatched rows, a trigger's transition table) are no change of
//! its transaction: a table another session commits under the name meanwhile
//! stays, live and after two forced ends, and no answer shows the name the
//! rows are held under. The scenes are in `statement_tables/`:
//!
//! ```text
//! ## name what it is
//! A: statement -> answer          connections A, B, C; no answer: no rows
//! A&: statement                   sent, its answer read by `A=:`
//! F: statement -> answer          after the scene, live and after each start
//!        -> answer || answer      READ COMMITTED || REPEATABLE READ
//! ```
//!
//! The answers are PostgreSQL 18.6's but for the refusals SPG words its own
//! way and what a body does not see yet.

use std::collections::BTreeMap;
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use crate::common::{ChildGuard, ServerBuilder};
use crate::e2e_database_names_920::login;
use crate::e2e_error_position_900::{field, send_msg};
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, err_of, exec_ok, query_scalar, read_packet, send_query,
};
use crate::e2e_table_locks_920::{connect, msg, q, unique_dir};

const RELATIONS: &str = "SELECT coalesce(string_agg(n.nspname || '.' || c.relname || ':' || \
     c.relkind::text, ' ' ORDER BY n.nspname, c.relname), '(none)') FROM pg_class c JOIN \
     pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname IN ('public', 's2')";

/// What the name of a statement's own table starts with, and one in SQL.
const KEPT: &str = "__spg_\u{1}";
const KEPT_NAME: &str = r#"U&"__spg_\0001with\0001b""#;

/// Time for a statement sent and not waited for to reach its body or a lock.
const UNDER_WAY: Duration = Duration::from_millis(300);

/// A server whose log holds each statement as it was written.
fn spawn(dir: &Path) -> (std::process::Child, String) {
    let (child, addrs) = ServerBuilder::new()
        .env("SPG_WAL_COMPRESSION", "none")
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    (child, addrs.pgwire.expect("pgwire"))
}

/// How many of the server's files hold `text`.
fn files_with(dir: &Path, text: &str) -> usize {
    let mut found = 0;
    for entry in std::fs::read_dir(dir).expect("the data directory") {
        let path = entry.expect("an entry").path();
        found += if path.is_dir() {
            files_with(&path, text)
        } else {
            let held = std::fs::read(&path).unwrap_or_default();
            usize::from(held.windows(text.len()).any(|w| w == text.as_bytes()))
        };
    }
    found
}

struct Conn {
    stream: TcpStream,
    unread: usize,
}

impl Conn {
    /// Send each statement of a line on its own.
    fn send(&mut self, sql: &str) {
        let parts: Vec<&str> = if sql.contains("$$") {
            vec![sql]
        } else {
            sql.split("; ").collect()
        };
        for part in &parts {
            let mut body = part.as_bytes().to_vec();
            body.push(0);
            send_msg(&mut self.stream, b'Q', &body);
        }
        self.unread += parts.len();
    }

    fn answer(&mut self) -> String {
        let mut out = Vec::new();
        while self.unread > 0 {
            let (ty, body) = msg(&mut self.stream);
            match ty {
                b'Z' => self.unread -= 1,
                b'D' => out.push(row(&body)),
                b'E' | b'N' => out.push(report(&body)),
                _ => {}
            }
        }
        if out.is_empty() {
            out.push(String::from("(ok)"));
        }
        out.join(" | ")
    }

    fn ask(&mut self, sql: &str) -> String {
        self.send(sql);
        self.answer()
    }
}

fn row(body: &[u8]) -> String {
    let mut at = 2;
    let mut cells = Vec::new();
    while at < body.len() {
        let len = i32::from_be_bytes(body[at..at + 4].try_into().expect("a length"));
        at += 4;
        let len = usize::try_from(len).unwrap_or(0);
        cells.push(String::from_utf8_lossy(&body[at..at + len]).into_owned());
        at += len;
    }
    cells.join("|")
}

fn report(body: &[u8]) -> String {
    let get = |c| field(body, c).unwrap_or_default();
    let mut out = format!("{}:  {}", get(b'S'), get(b'M'));
    if let Some(at) = field(body, b'P') {
        out.push_str(&format!(" at character {at}"));
    }
    out
}

/// `line` as who, the statement and the answer wanted at this level.
fn step(line: &str, repeatable: bool) -> (&str, &str, &str) {
    let (who, rest) = line.split_once(':').expect("who: statement");
    // an answer may be a plan, with arrows of its own
    let (sql, want) = rest.split_once(" -> ").unwrap_or((rest, "(ok)"));
    let (first, second) = want.split_once(" || ").unwrap_or((want, want));
    (who, sql.trim(), if repeatable { second } else { first })
}

struct Checks {
    level: &'static str,
    scene: String,
    asked: usize,
    wrong: Vec<String>,
}

impl Checks {
    fn check(&mut self, when: &str, sql: &str, got: &str, want: &str) {
        self.asked += 1;
        // the position where a body's error is reported is not the scene's
        let unplaced = got.split(" at character ").next().unwrap_or(got);
        let inside = got.contains('\u{1}') || got.contains("\\u{1}") || got.contains("\\x01");
        if (got != want && (want.contains(" at character ") || unplaced != want)) || inside {
            self.wrong.push(format!(
                "{} {} {when}: {sql}\n  want {want}\n  got  {got}",
                self.level, self.scene
            ));
        }
    }
}

fn play(lines: &[&str], dir: &Path, repeatable: bool, checks: &mut Checks) {
    let (mut child, mut addr) = spawn(dir);
    let mut guard = ChildGuard(child);
    let mut conns: BTreeMap<char, Conn> = BTreeMap::new();
    let mut last = Vec::new();
    for line in lines {
        let (who, sql, want) = step(line, repeatable);
        if who == "F" {
            last.push((sql, want));
            continue;
        }
        let conn = conns
            .entry(who.chars().next().expect("a connection"))
            .or_insert_with(|| Conn {
                stream: connect(&addr),
                unread: 0,
            });
        let sql = match sql {
            "BEGIN" if repeatable => "BEGIN ISOLATION LEVEL REPEATABLE READ",
            other => other,
        };
        if who.ends_with('&') {
            conn.send(sql);
            std::thread::sleep(UNDER_WAY);
        } else if who.ends_with('=') {
            let got = conn.answer();
            checks.check(who, "", &got, want);
        } else {
            let got = conn.ask(sql);
            checks.check(who, sql, &got, want);
        }
    }
    drop(conns);
    for when in ["live", "start 1", "start 2"] {
        let mut conn = Conn {
            stream: connect(&addr),
            unread: 0,
        };
        for (sql, want) in &last {
            let sql = if *sql == "(relations)" {
                RELATIONS
            } else {
                sql
            };
            let got = conn.ask(sql);
            checks.check(when, sql, &got, want);
        }
        guard.0.kill().expect("kill");
        guard.0.wait().expect("wait");
        // the log has the statements, and no name of a statement's own table
        if when == "live" {
            assert!(files_with(dir, "CREATE TABLE") > 0, "{}", checks.scene);
        }
        assert_eq!(files_with(dir, KEPT), 0, "{} {when}", checks.scene);
        if when != "start 2" {
            (child, addr) = spawn(dir);
            guard = ChildGuard(child);
        }
    }
}

fn replay(recorded: &str, level: &'static str) {
    let mut checks = Checks {
        level,
        scene: String::new(),
        asked: 0,
        wrong: Vec::new(),
    };
    let mut scenes = 0;
    for block in format!("\n{recorded}").split("\n## ").skip(1) {
        let mut lines = block.lines().filter(|l| !l.is_empty());
        checks.scene = lines.next().expect("a title").to_string();
        let lines: Vec<&str> = lines.collect();
        play(&lines, &unique_dir(), level == "rr", &mut checks);
        scenes += 1;
    }
    assert!(scenes > 0 && checks.asked > 5 * scenes, "nothing was read");
    assert!(checks.wrong.is_empty(), "{}", checks.wrong.join("\n"));
}

macro_rules! scenes {
    ($($name:ident)*) => {$(
        mod $name {
            const SCENES: &str =
                include_str!(concat!("statement_tables/", stringify!($name), ".txt"));

            #[test]
            fn read_committed() {
                super::replay(SCENES, "rc");
            }

            #[test]
            fn repeatable_read() {
                super::replay(SCENES, "rr");
            }
        }
    )*};
}

scenes! {
    bodies
    body_misses
    body_reads
    committed_name
    during
    fields
    in_place
    listed
    names
    nested
    other_commits
    sources
    temporary
    with_schema
    writing
}

/// A relation cannot be given the name of a statement's own table, wherever
/// it is put; any other name with the character in it is a name.
#[test]
fn a_statements_name_is_refused() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let mut guard = ChildGuard(child);
    let mut a = connect(&addr);
    for sql in [
        "CREATE TABLE o (i int)",
        "CREATE VIEW v AS SELECT 1 AS i",
        "CREATE MATERIALIZED VIEW m AS SELECT 1 AS i",
        "CREATE SEQUENCE s",
        "CREATE SCHEMA s2",
        "CREATE DATABASE other",
    ] {
        q(&mut a, sql).expect(sql);
    }
    let mut other = login(&addr, Some("other")).expect("the other database");
    let refused = |s: &mut TcpStream, sql: &str| {
        let sql = sql.replace('@', KEPT_NAME);
        let want = r#"42602 invalid name "__spg_\u{1}with\u{1}b""#;
        assert_eq!(q(s, &sql).expect_err(&sql), want, "{sql}");
    };
    for sql in [
        "CREATE TABLE @ (i int)",
        "CREATE TEMP TABLE @ (i int)",
        "CREATE TABLE @ AS SELECT 1 AS i",
        "CREATE TABLE s2.@ (i int)",
        "ALTER TABLE o RENAME TO @",
        "CREATE VIEW @ AS SELECT 1 AS i",
        "ALTER VIEW v RENAME TO @",
        "CREATE MATERIALIZED VIEW @ AS SELECT 1 AS i",
        "ALTER MATERIALIZED VIEW m RENAME TO @",
        "CREATE SEQUENCE @",
        "ALTER SEQUENCE s RENAME TO @",
    ] {
        refused(&mut a, sql);
    }
    refused(&mut other, "CREATE TABLE @ (i int)");
    for sql in [
        r#"CREATE TABLE U&"\0001with\0001b" (i int)"#,
        r#"CREATE TABLE U&"x\0001b" (i int)"#,
        "CREATE TABLE __spg_with (i int)",
        "ALTER TABLE o SET SCHEMA s2",
        "ALTER SCHEMA s2 RENAME TO s3",
        "INSERT INTO s3.o VALUES (1)",
    ] {
        q(&mut a, sql).expect(sql);
    }
    // pg_class shows none of them, before and after a forced end
    let held = "SELECT count(*) FROM pg_class WHERE relname LIKE '\\_\\_spg\\_' || chr(1) || '%'";
    for (s, sql, want) in [(&mut a, held, "0"), (&mut other, held, "0")] {
        assert_eq!(q(s, sql).expect(sql), [want]);
    }
    drop((a, other));
    guard.0.kill().expect("kill");
    guard.0.wait().expect("wait");
    assert_eq!(files_with(&dir, KEPT), 0);
    let (child, addr) = spawn(&dir);
    let _guard = ChildGuard(child);
    let mut a = connect(&addr);
    assert_eq!(q(&mut a, held).expect(held), ["0"]);
    let kept = "SELECT i FROM s3.o";
    assert_eq!(q(&mut a, kept).expect(kept), ["1"]);
}

#[test]
fn a_statements_name_is_refused_over_the_mysql_port() {
    let dir = unique_dir();
    let (child, addrs) = ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_mysqlwire()
        .spawn();
    let _guard = ChildGuard(child);
    let mut a = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    exec_ok(&mut a, "CREATE TABLE o (i int)");
    for sql in [
        format!("CREATE TABLE `{KEPT}with\u{1}b` (i int)"),
        format!("RENAME TABLE o TO `{KEPT}with\u{1}b`"),
        format!("ALTER TABLE o RENAME TO `{KEPT}with\u{1}b`"),
    ] {
        let text = err_of(&mut a, &sql).2;
        assert!(text.contains("invalid name"), "{sql}: {text}");
    }
    exec_ok(&mut a, "CREATE TABLE `x\u{1}b` (i int)");
    exec_ok(&mut a, "INSERT INTO o VALUES (1)");
}

/// A function of the statement sleeps while another connection makes a table
/// of the WITH query's name.
#[test]
fn a_mysql_transaction_keeps_the_others_table() {
    let with = "WITH b AS (SELECT 1 AS i UNION ALL SELECT 2) \
                UPDATE x SET i = i + 10 + f() WHERE i IN (SELECT i FROM b)";
    for read_committed in [true, false] {
        let dir = unique_dir();
        let start = || {
            let (child, addrs) = ServerBuilder::new()
                .arg_path(&dir.join("d.spgdb"))
                .arg("-")
                .arg_path(&dir.join("d.wal"))
                .with_mysqlwire()
                .spawn();
            (ChildGuard(child), addrs.mysqlwire.expect("mysql"))
        };
        let (mut guard, mut addr) = start();
        let mut a = auth_open_mode_with_db(&addr, "app");
        let mut b = auth_open_mode_with_db(&addr, "app");
        for sql in [
            "CREATE TABLE x (i int)",
            "INSERT INTO x VALUES (1), (2)",
            "CREATE TABLE z (i int)",
            "CREATE FUNCTION f() RETURNS int RETURN SLEEP(1) + (SELECT COUNT(*) FROM z)",
        ] {
            exec_ok(&mut a, sql);
        }
        if read_committed {
            let level = "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED";
            exec_ok(&mut a, level);
        }
        exec_ok(&mut a, "BEGIN");
        send_query(&mut a, with);
        std::thread::sleep(UNDER_WAY);
        exec_ok(&mut b, "CREATE TABLE b (x int, y int)");
        exec_ok(&mut b, "INSERT INTO b VALUES (9, 9)");
        assert_eq!(read_packet(&mut a).1[0], 0, "{with}");
        exec_ok(&mut a, "COMMIT");
        for when in ["live", "start 1", "start 2"] {
            let mut c = auth_open_mode_with_db(&addr, "app");
            let (x, y) = ("SELECT x + y FROM b", "SELECT SUM(i) FROM x");
            assert_eq!(query_scalar(&mut c, x), "18", "{when} {read_committed}");
            assert_eq!(query_scalar(&mut c, y), "23", "{when} {read_committed}");
            guard.0.kill().expect("kill");
            guard.0.wait().expect("wait");
            if when != "start 2" {
                (guard, addr) = start();
            }
        }
    }
}
