//! The position of an error, over the simple protocol and over Parse,
//! Bind and Execute, against PostgreSQL 18.6 measured over the wire.
//!
//! PostgreSQL sends the same `P` field whichever protocol carried the
//! statement, counted from the first character of the Parse text. An
//! error raised at Execute used to carry none, and one raised at Parse
//! was counted past the text's leading white space. An ALTER TABLE's
//! DEFAULT, a CREATE DOMAIN's CHECK and a CREATE POLICY are analysed
//! apart from the statement's text, so their errors carry no position,
//! while a type or a collation an ALTER TABLE gives a column keeps one.

use std::net::TcpStream;

use crate::common;
use crate::e2e_error_position_900::{field, open, query, read_until_ready, run, send_msg};

fn server() -> (common::ChildGuard, TcpStream) {
    let dir = common::tmp_base().join(format!("spg-e2e-execpos-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(
        &mut s,
        "CREATE TABLE t (id int PRIMARY KEY, n int, s varchar(3), a text)",
    );
    run(&mut s, "INSERT INTO t VALUES (1, 1, 'x', 'a')");
    (guard, s)
}

/// `sql` parsed, bound and executed under one Sync.
fn extended(s: &mut TcpStream, sql: &str) -> Vec<crate::e2e_error_position_900::PgMessage> {
    send_msg(s, b'P', format!("\0{sql}\0\0\0").as_bytes());
    send_msg(s, b'B', b"\0\0\0\0\0\0\0\0");
    send_msg(s, b'E', b"\0\0\0\0\0");
    send_msg(s, b'S', &[]);
    read_until_ready(s)
}

/// Each statement's `SQLSTATE @position` over each protocol that differs
/// from what PostgreSQL 18.6 answers.
fn differences(cases: &[(&str, &str, Option<u32>)]) -> Vec<String> {
    let (_guard, mut s) = server();
    let mut wrong = Vec::new();
    for &(sql, code, position) in cases {
        let want = format!("{code} @{position:?}");
        for (protocol, msgs) in [
            ("simple", query(&mut s, sql)),
            ("extended", extended(&mut s, sql)),
        ] {
            let got = msgs.iter().find(|m| m.ty == b'E').map_or_else(
                || "no error".to_string(),
                |e| {
                    let p = field(&e.body, b'P').map(|p| p.parse::<u32>().unwrap());
                    format!("{} @{p:?}", field(&e.body, b'C').unwrap_or_default())
                },
            );
            if got != want {
                wrong.push(format!("{protocol} {sql:?}: {got}, PostgreSQL {want}"));
            }
        }
    }
    wrong
}

#[test]
fn execute_errors_carry_the_position_postgres_sends() {
    let cases = [
        ("CREATE TABLE x1 (a nosuchtype)", "42704", Some(20)),
        (
            "CREATE TABLE x1 (a nosuchschema.sometype)",
            "3F000",
            Some(20),
        ),
        ("CREATE TABLE nosuchschema.x1 (a int)", "3F000", Some(14)),
        ("CREATE TABLE x1 (a int DEFAULT 'abc')", "22P02", Some(32)),
        (
            "CREATE TABLE x1 (a int CHECK (nope > 0))",
            "42703",
            Some(31),
        ),
        (
            "CREATE TABLE x1 (a int, PRIMARY KEY (b))",
            "42703",
            Some(25),
        ),
        ("CREATE TABLE x1 (LIKE nosuchtable)", "42P01", Some(23)),
        (
            "CREATE TABLE x1 (a text COLLATE nosuchcoll)",
            "42704",
            Some(25),
        ),
        ("ALTER TABLE t ADD COLUMN z nosuchtype", "42704", Some(28)),
        (
            "ALTER TABLE t ALTER COLUMN n TYPE nosuchtype",
            "42704",
            Some(35),
        ),
        (
            "ALTER TABLE t ALTER COLUMN n TYPE int USING nope",
            "42703",
            Some(45),
        ),
        ("CREATE DOMAIN dd AS nosuchtype", "42704", Some(21)),
        ("CREATE INDEX ix ON t ((nope + 1))", "42703", Some(24)),
        ("CREATE VIEW v AS SELECT nope FROM t", "42703", Some(25)),
        (
            "INSERT INTO t (id, n) VALUES (10, 'abc')",
            "22P02",
            Some(35),
        ),
        ("INSERT INTO t (id, n) VALUES (10, nope)", "42703", Some(35)),
        ("UPDATE t SET n = 'abc'", "22P02", Some(18)),
        ("INSERT INTO t (id) VALUES (1)", "23505", None),
        ("SELECT n / 0 FROM t", "22012", None),
        ("\n  CREATE TABLE x1 (a nosuchtype)", "42704", Some(23)),
        (
            "   INSERT INTO t (id, n) VALUES (10, nope)",
            "42703",
            Some(38),
        ),
        ("  SELECT nope FROM t", "42703", Some(10)),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

#[test]
fn a_clause_postgres_analyses_apart_has_no_position() {
    let cases = [
        (
            "ALTER TABLE t ADD COLUMN z int DEFAULT 'abc'",
            "22P02",
            None,
        ),
        (
            "ALTER TABLE t ADD COLUMN z int DEFAULT 1 + 'abc'",
            "22P02",
            None,
        ),
        ("ALTER TABLE t ADD z int DEFAULT 'abc'", "22P02", None),
        (
            "CREATE DOMAIN dm1 AS text CHECK (VALUE COLLATE case_insensitive <> '')",
            "42704",
            None,
        ),
        (
            "CREATE POLICY p1 ON t USING (a COLLATE nocase = 'x')",
            "42704",
            None,
        ),
        // a column's type and collation are not
        (
            "ALTER TABLE t ADD COLUMN z nosuchschema.sometype",
            "3F000",
            Some(28),
        ),
        (
            "ALTER TABLE t ALTER COLUMN n TYPE nosuchschema.sometype",
            "3F000",
            Some(35),
        ),
        (
            "ALTER TABLE t ALTER COLUMN n SET DATA TYPE text COLLATE nosuchcoll",
            "42704",
            Some(49),
        ),
        (
            "ALTER TABLE t ADD COLUMN z text DEFAULT 'x' COLLATE nosuchcoll",
            "42704",
            Some(45),
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}
