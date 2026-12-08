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
    run(&mut s, "CREATE TABLE \"表\" (n int)");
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

/// `sql` parsed with the parameter types `oids`, bound with `params` as
/// text and executed under one Sync.
fn bound(
    s: &mut TcpStream,
    sql: &str,
    params: &[&str],
    oids: &[u32],
) -> Vec<crate::e2e_error_position_900::PgMessage> {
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

/// The first error's `SQLSTATE @position`.
fn answer(msgs: &[crate::e2e_error_position_900::PgMessage]) -> String {
    msgs.iter().find(|m| m.ty == b'E').map_or_else(
        || "no error".to_string(),
        |e| {
            let p = field(&e.body, b'P').map(|p| p.parse::<u32>().unwrap());
            format!("{} @{p:?}", field(&e.body, b'C').unwrap_or_default())
        },
    )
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
            let got = answer(&msgs);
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

#[test]
fn a_syntax_error_in_a_clause_analysed_apart_keeps_its_position() {
    let cases = [
        ("CREATE POLICY p ON t USING (a = )", "42601", Some(33)),
        (
            "CREATE POLICY p ON t USING (a = ) WITH CHECK (true)",
            "42601",
            Some(33),
        ),
        (
            "CREATE POLICY p ON t WITH CHECK (a = = 1)",
            "42601",
            Some(38),
        ),
        ("ALTER TABLE t ALTER n SET DEFAULT (1 +)", "42601", Some(39)),
        (
            "ALTER TABLE t ALTER COLUMN n SET DEFAULT 1 +",
            "42601",
            Some(45),
        ),
        (
            "ALTER TABLE t ADD COLUMN z int DEFAULT (1 +)",
            "42601",
            Some(44),
        ),
        (
            "ALTER TABLE t ADD CONSTRAINT k CHECK (n > )",
            "42601",
            Some(43),
        ),
        (
            "CREATE DOMAIN dm2 AS int CHECK (VALUE > )",
            "42601",
            Some(41),
        ),
        // an analysis error there still has none
        ("CREATE POLICY p ON t USING (nope = 1)", "42703", None),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

#[test]
fn a_position_after_multibyte_text_is_counted_in_characters() {
    let cases = [
        (
            "ALTER TABLE \"表\" ADD COLUMN z nosuchschema.t",
            "3F000",
            Some(30),
        ),
        (
            "ALTER TABLE \"表\" ALTER COLUMN n TYPE nosuchschema.t",
            "3F000",
            Some(37),
        ),
        (
            "ALTER TABLE \"表\" ADD COLUMN z nosuchtype",
            "42704",
            Some(30),
        ),
        ("CREATE TABLE \"é1\" (a nosuchschema.t)", "3F000", Some(22)),
        (
            "/* 表 */ CREATE TABLE nosuchschema.x1 (a int)",
            "3F000",
            Some(22),
        ),
        (
            "CREATE TABLE nosuchschema.\"表x\" (a int)",
            "3F000",
            Some(14),
        ),
        (
            "CREATE FUNCTION \"é\"() RETURNS nosuchtype AS 'select 1' LANGUAGE sql",
            "42704",
            None,
        ),
    ];
    assert_eq!(differences(&cases), Vec::<String>::new());
}

#[test]
fn a_bound_statement_keeps_the_position_of_its_text() {
    let cases: [(&str, &[&str], &str, Option<u32>); 11] = [
        (
            "INSERT INTO t (id, n) VALUES ($1, 'abc')",
            &["10"],
            "22P02",
            Some(35),
        ),
        (
            "INSERT INTO t (id, n) VALUES ($1, nope)",
            &["10"],
            "42703",
            Some(35),
        ),
        (
            "INSERT INTO t (id, n) VALUES ($1, 'abc'::int)",
            &["10"],
            "22P02",
            Some(35),
        ),
        (
            "UPDATE t SET n = 'abc' WHERE id = $1",
            &["1"],
            "22P02",
            Some(18),
        ),
        (
            "UPDATE t SET n = $1 WHERE nope = 1",
            &["1"],
            "42703",
            Some(27),
        ),
        (
            "   UPDATE t SET n = 'abc' WHERE id = $1",
            &["1"],
            "22P02",
            Some(21),
        ),
        (
            "INSERT INTO \"表\" (n) VALUES ($1), ('abc')",
            &["1"],
            "22P02",
            Some(35),
        ),
        ("INSERT INTO t (id) VALUES ($1)", &["1"], "23505", None),
        (
            "INSERT INTO t (id, n) VALUES ($1, $2)",
            &["11", "abc"],
            "22P02",
            None,
        ),
        (
            "INSERT INTO t (id, n) VALUES ($1, 1/0)",
            &["10"],
            "22012",
            None,
        ),
        (
            "DELETE FROM t WHERE n = 'abc' AND id = $1",
            &["1"],
            "22P02",
            Some(25),
        ),
    ];
    let cases = cases.map(|(sql, params, code, at)| (sql, params, &[][..], code, at));
    assert_eq!(bound_differences(&cases), Vec::<String>::new());
}

type BoundCase<'a> = (&'a str, &'a [&'a str], &'a [u32], &'a str, Option<u32>);

/// Each bound statement's `SQLSTATE @position`, in autocommit and inside a
/// transaction block, that differs from what PostgreSQL 18.6 answers.
fn bound_differences(cases: &[BoundCase<'_>]) -> Vec<String> {
    let (_guard, mut s) = server();
    let mut wrong = Vec::new();
    for &(sql, params, oids, code, position) in cases {
        let want = format!("{code} @{position:?}");
        let alone = answer(&bound(&mut s, sql, params, oids));
        run(&mut s, "BEGIN");
        let in_block = answer(&bound(&mut s, sql, params, oids));
        run(&mut s, "ROLLBACK");
        for (how, got) in [("autocommit", alone), ("in a transaction", in_block)] {
            if got != want {
                wrong.push(format!(
                    "{how} {sql:?} {params:?}: {got}, PostgreSQL {want}"
                ));
            }
        }
    }
    wrong
}

/// A bound value PostgreSQL refuses has no position, even where a literal
/// of the statement's text reads the same.
#[test]
fn a_refused_bound_value_has_no_position() {
    let cases: [BoundCase<'_>; 6] = [
        (
            "INSERT INTO t (id, a, n) VALUES (11, 'abc', $1::text::int)",
            &["abc"],
            &[],
            "22P02",
            None,
        ),
        (
            "INSERT INTO t (id, a, n) VALUES (11, 'abc', $1::text::int)",
            &["abc"],
            &[25],
            "22P02",
            None,
        ),
        (
            "UPDATE t SET a = 'abc', n = $1::text::int",
            &["abc"],
            &[25],
            "22P02",
            None,
        ),
        (
            "SELECT 'abc', $1::text::int",
            &["abc"],
            &[25],
            "22P02",
            None,
        ),
        (
            "SELECT $1::text::int, 'abc'",
            &["abc"],
            &[25],
            "22P02",
            None,
        ),
        (
            "DELETE FROM t WHERE a = 'abc' OR n = $1::text::int",
            &["abc"],
            &[25],
            "22P02",
            None,
        ),
    ];
    assert_eq!(bound_differences(&cases), Vec::<String>::new());
}

/// A literal after a parameter whose value is written in as more than one
/// token (`-5`, a date) keeps its position in the client's text.
#[test]
fn a_position_after_a_value_of_several_tokens() {
    let cases: [BoundCase<'_>; 5] = [
        (
            "INSERT INTO t (id, n) VALUES ($1, 'abc')",
            &["-5"],
            &[23],
            "22P02",
            Some(35),
        ),
        (
            "INSERT INTO t (id, n, a) VALUES ($1, 1, 'x'), (12, 'abc', 'y')",
            &["-5"],
            &[23],
            "22P02",
            Some(52),
        ),
        (
            "UPDATE t SET d = $1, n = 'abc'",
            &["2020-01-01"],
            &[1082],
            "22P02",
            Some(26),
        ),
        (
            "UPDATE t SET n = $1, d = 'not a date'",
            &["-5"],
            &[23],
            "22007",
            Some(26),
        ),
        (
            "UPDATE t SET a = $1, d = 'not a date'",
            &["x"],
            &[25],
            "22007",
            Some(26),
        ),
    ];
    assert_eq!(bound_differences(&cases), Vec::<String>::new());
}

#[test]
fn a_query_after_multibyte_text_keeps_its_position() {
    let cases = [(
        "CREATE VIEW \"表表表表表表\" AS SELECT nosuchfn()",
        "42883",
        Some(32),
    )];
    assert_eq!(differences(&cases), Vec::<String>::new());
}
