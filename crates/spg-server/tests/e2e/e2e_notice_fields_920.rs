//! Notices over the extended protocol, and the fields a notice carries,
//! against PostgreSQL 18.6 measured over the wire.
//!
//! Execute sends what a statement raised ahead of its CommandComplete or
//! its error, in the order PostgreSQL does; a notice a row raised before
//! the statement failed used to arrive ahead of the next statement's
//! ParseComplete instead. A position comes only from the engine: a RAISE
//! text holding U+001F and `P<digits>` was sent as a position field, and a
//! large one overflowed the offset of a later statement in the message.

use std::net::TcpStream;

use crate::common;
use crate::e2e_error_position_900::{
    PgMessage, field, open, query, read_until_ready, run, send_msg,
};

fn server() -> (common::ChildGuard, TcpStream) {
    let dir = common::tmp_base().join(format!("spg-e2e-noticef-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let guard = common::ChildGuard(raw);
    let s = open(addrs.pgwire.as_ref().unwrap());
    (guard, s)
}

/// The notices, rows, completions and errors of `msgs`, in order; a notice
/// shows every field it carries but the severity's untranslated copy.
fn answered(msgs: &[PgMessage]) -> Vec<String> {
    let f = |m: &PgMessage, c| field(&m.body, c).unwrap_or_default();
    msgs.iter()
        .filter_map(|m| match m.ty {
            b'N' => Some(match field(&m.body, b'P') {
                Some(p) => format!("N {} {} {} @{p}", f(m, b'S'), f(m, b'C'), f(m, b'M')),
                None => format!("N {} {} {}", f(m, b'S'), f(m, b'C'), f(m, b'M')),
            }),
            b'E' => Some(format!("E {} {}", f(m, b'C'), f(m, b'M'))),
            b'D' => Some("D".to_string()),
            b'C' => Some(format!(
                "C {}",
                String::from_utf8_lossy(m.body.strip_suffix(b"\0").unwrap_or(&m.body))
            )),
            _ => None,
        })
        .collect()
}

/// `sql` parsed, bound, described and executed under one Sync.
pub(crate) fn extended(s: &mut TcpStream, sql: &str) -> Vec<PgMessage> {
    send_msg(s, b'P', format!("\0{sql}\0\0\0").as_bytes());
    send_msg(s, b'B', b"\0\0\0\0\0\0\0\0");
    send_msg(s, b'D', b"P\0");
    send_msg(s, b'E', b"\0\0\0\0\0");
    send_msg(s, b'S', &[]);
    read_until_ready(s)
}

fn notice(text: &str) -> String {
    format!("N NOTICE 00000 {text}")
}

#[test]
fn execute_sends_each_notice_where_postgres_does() {
    let (_guard, mut s) = server();
    run(&mut s, "CREATE TABLE t(a text)");
    run(&mut s, "INSERT INTO t VALUES ('b'), ('A')");
    run(
        &mut s,
        "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS \
         $$BEGIN RAISE NOTICE 'in f'; RETURN 1; END$$",
    );
    run(
        &mut s,
        "CREATE FUNCTION g() RETURNS int LANGUAGE plpgsql AS \
         $$BEGIN RAISE NOTICE 'before'; RAISE EXCEPTION 'boom'; END$$",
    );
    let skipping = |t: &str| notice(&format!("table \"{t}\" does not exist, skipping"));
    for (sql, want) in [
        (
            "DROP TABLE IF EXISTS nope",
            vec![skipping("nope"), "C DROP TABLE".into()],
        ),
        (
            "DROP TABLE IF EXISTS nope2, t2",
            vec![skipping("nope2"), skipping("t2"), "C DROP TABLE".into()],
        ),
        (
            "SELECT f()",
            vec![notice("in f"), "D".into(), "C SELECT 1".into()],
        ),
        (
            "SELECT f() FROM t",
            vec![
                notice("in f"),
                "D".into(),
                notice("in f"),
                "D".into(),
                "C SELECT 2".into(),
            ],
        ),
        ("SELECT g()", vec![notice("before"), "E P0001 boom".into()]),
        ("SELECT 1", vec!["D".into(), "C SELECT 1".into()]),
    ] {
        assert_eq!(answered(&extended(&mut s, sql)), want, "{sql}");
    }
    // PostgreSQL tags it DO; the notices come first either way
    let got = answered(&extended(
        &mut s,
        "DO $$BEGIN RAISE NOTICE 'hello'; RAISE WARNING 'w1'; END$$",
    ));
    assert_eq!(
        got[..2],
        [notice("hello"), "N WARNING 01000 w1".to_string()],
        "{got:?}"
    );
    assert_eq!(got.len(), 3, "{got:?}");
}

/// PostgreSQL 18.6 sends the RAISE text with no P field; SPG still cuts
/// the text at the U+001F, but places nothing.
#[test]
fn raised_text_never_becomes_a_position() {
    let (_guard, mut s) = server();
    for (sql, both) in [
        ("DO $$BEGIN RAISE NOTICE 'x\u{1f}P5'; END$$", true),
        (
            "DO $$BEGIN RAISE NOTICE 'x\u{1f}P99999999999999999999999'; END$$",
            true,
        ),
        // a later statement's offset in the message added to it overflowed
        (
            "SELECT 1; DO $$BEGIN RAISE NOTICE 'x\u{1f}P18446744073709551615'; END$$",
            false,
        ),
        ("DROP TABLE IF EXISTS \"q\u{1f}P3\"", true),
    ] {
        let mut runs = vec![query(&mut s, sql)];
        if both {
            runs.push(extended(&mut s, sql));
        }
        for msgs in runs {
            let notices: Vec<_> = msgs.iter().filter(|m| m.ty == b'N').collect();
            assert_eq!(notices.len(), 1, "{sql}: {:?}", answered(&msgs));
            assert_eq!(field(&notices[0].body, b'P'), None, "{sql}");
            assert!(!msgs.iter().any(|m| m.ty == b'E'), "{sql}");
        }
    }
    assert_eq!(answered(&query(&mut s, "SELECT 1")), ["D", "C SELECT 1"]);
}

/// A column may declare a MySQL or SPG collation over PostgreSQL's wire, as
/// before 9.2.0's expression refusals (PostgreSQL 18.6 refuses each with
/// 42704); only the spellings this build cannot perform warn.
#[test]
fn a_column_may_still_declare_a_mysql_collation() {
    let (_guard, mut s) = server();
    let cannot = |name: &str| {
        format!(
            "N WARNING 01000 column \"a\" declares COLLATE \"{name}\", which this build cannot \
             perform; SPG records the declaration and orders this column by bytes (the C \
             collation)"
        )
    };
    for (sql, want) in [
        (
            "CREATE TABLE c1(a text COLLATE utf8mb4_bin)",
            vec!["C CREATE TABLE".to_string()],
        ),
        (
            "CREATE TABLE c2(a text COLLATE nocase)",
            vec![cannot("nocase"), "C CREATE TABLE".into()],
        ),
        (
            "CREATE TABLE c3(a varchar(10) COLLATE utf8mb4_0900_ai_ci)",
            vec![cannot("utf8mb4_0900_ai_ci"), "C CREATE TABLE".into()],
        ),
        (
            "CREATE TABLE c4(a text COLLATE binary)",
            vec!["C CREATE TABLE".into()],
        ),
        (
            "CREATE TABLE c5(a text COLLATE \"utf8mb4_bin\")",
            vec!["C CREATE TABLE".into()],
        ),
        (
            "ALTER TABLE c1 ADD COLUMN b text COLLATE utf8mb4_bin",
            vec!["C ALTER TABLE".into()],
        ),
    ] {
        assert_eq!(answered(&query(&mut s, sql)), want, "{sql}");
    }
}

/// MySQL's own refusal of a fractional precision above 6, unchanged by the
/// PostgreSQL warning: MySQL 9.7.4 answers the same.
#[test]
fn a_mysql_timestamp_over_six_is_still_refused() {
    use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, spawn};
    let (_guard, addr) = spawn();
    let mut conn = auth_open_mode(&addr);
    for (sql, column) in [
        ("CREATE TABLE t (a TIMESTAMP(7))", "a"),
        ("CREATE TABLE t (b DATETIME(7))", "b"),
    ] {
        assert_eq!(
            err_of(&mut conn, sql),
            (
                1426,
                "42000".to_string(),
                format!("Too-big precision 7 specified for '{column}'. Maximum is 6.")
            ),
            "{sql}"
        );
    }
}
