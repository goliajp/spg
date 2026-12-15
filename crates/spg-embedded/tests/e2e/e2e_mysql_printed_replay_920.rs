//! 9.2.0 — a statement the embedded log holds as printed from its syntax
//! tree (a bound statement) is read back as printed, in a MySQL session
//! too, while the statement still runs in that session.
//!
//! The printer writes PostgreSQL's spelling (`"K2"`, `'a\b'`, `'it''s'`).
//! Read in the MySQL session's own lexing, 21 of 28 bound INSERTs failed
//! to parse and `a\b` was stored as `a` and a backspace (measured on
//! 282b0565d, replaying by hand); read as printed, all 28 came back.

use crate::e2e_mysql_session_replay_920::{
    MYSQL, PRINTED, Scratch, TEXT, TX, TX_PARTS, assert_logged, crash_reads_the_same, open, read,
    records, restored, run, types,
};
use spg_embedded::{Database, Value};

const VALUES: [&str; 9] = [
    r"a\b",
    "it's",
    r"a\'b",
    "x\";y",
    "new\nline",
    r"nul\0",
    r"tail\",
    r"\",
    "",
];

/// Every value of [`VALUES`] as one line, `a|s`, numbered from `0`.
fn lines(extra: &[&str]) -> String {
    let mut out: Vec<String> = VALUES
        .iter()
        .enumerate()
        .map(|(n, v)| format!("{n}|{v}"))
        .collect();
    out.extend(extra.iter().map(|e| (*e).to_string()));
    out.join("\n")
}

const READS: [&str; 4] = [
    "SELECT a, s FROM k ORDER BY a",
    "SELECT a, s FROM `K2` ORDER BY a",
    "SELECT a, `c d` FROM `q\"t` ORDER BY a",
    "SELECT a, s FROM n ORDER BY a",
];

/// The tables, in MySQL's spelling.
fn tables(d: &mut Database) {
    run(
        d,
        &[
            "CREATE TABLE k (a int, s varchar(40))",
            "CREATE TABLE `K2` (a int, s varchar(40))",
            "CREATE TABLE `q\"t` (a int, `c d` varchar(40))",
            "CREATE TABLE n (a int, s varchar(3))",
        ],
    );
}

/// The tables with an `id serial` column in front, whose INSERTs are
/// logged as text, created before the session turns MySQL (where a serial
/// column has to be a key).
fn serial_tables(d: &mut Database) {
    run(
        d,
        &[
            "CREATE TABLE k (id serial, a int, s varchar(40))",
            "CREATE TABLE \"K2\" (id serial, a int, s varchar(40))",
            "CREATE TABLE \"q\"\"t\" (id serial, a int, \"c d\" varchar(40))",
            "CREATE TABLE n (id serial, a int, s varchar(3))",
        ],
    );
}

/// The 28 bound INSERTs of a MySQL session, and one of a value too long.
fn bound_inserts(d: &mut Database) {
    for (t, cols) in [("k", "a, s"), ("`K2`", "a, s"), ("`q\"t`", "a, `c d`")] {
        let st = d
            .prepare(&format!("INSERT INTO {t} ({cols}) VALUES ($1, $2)"))
            .unwrap();
        for (n, v) in VALUES.iter().enumerate() {
            let n = i32::try_from(n).unwrap();
            d.execute_prepared(&st, &[Value::Int(n), Value::Text((*v).into())])
                .unwrap();
        }
    }
    let st = d
        .prepare(r#"INSERT INTO k (a, s) VALUES ($1, 'lit\\x\'"')"#)
        .unwrap();
    d.execute_prepared(&st, &[Value::Int(90)]).unwrap();
    let st = d
        .prepare("INSERT INTO n (a, s) VALUES ($1, 'toolong')")
        .unwrap();
    d.execute_prepared(&st, &[Value::Int(1)]).unwrap();
}

fn want() -> [String; 4] {
    [
        lines(&["90|lit\\x'\""]),
        lines(&[]),
        lines(&[]),
        "1|too".to_string(),
    ]
}

fn printed_autocommit(s: &Scratch) -> Database {
    let mut d = open(&s.db());
    serial_tables(&mut d);
    run(&mut d, &[MYSQL]);
    bound_inserts(&mut d);
    d
}

#[test]
fn the_printed_statements_of_a_mysql_session_read_back_after_a_crash() {
    let s = Scratch::new("printed");
    let d = printed_autocommit(&s);
    let t = types(&s.db());
    let printed_texts = t
        .windows(3)
        .filter(|w| w[0] == PRINTED && w[2] == TEXT)
        .count();
    assert_eq!(printed_texts, 29, "{t:02x?}");
    let want = want();
    let want: Vec<&str> = want.iter().map(String::as_str).collect();
    crash_reads_the_same(d, &s.db(), &READS, &want);
}

/// For [`crate::e2e_mysql_session_replay_920`]'s restore test.
pub(crate) fn restored_printed() {
    let s = Scratch::new("pitr-printed");
    let d = printed_autocommit(&s);
    d.simulate_crash();
    let want: Vec<String> = want().into();
    assert_eq!(restored(&s.db(), &READS), [want.clone(), want]);
}

#[test]
fn printed_statements_inside_a_transaction_read_back_after_a_crash() {
    let s = Scratch::new("printed-tx");
    let mut d = open(&s.db());
    run(&mut d, &[MYSQL]);
    tables(&mut d);
    run(&mut d, &["BEGIN"]);
    bound_inserts(&mut d);
    run(&mut d, &["COMMIT"]);
    let t = types(&s.db());
    assert!(t.windows(2).any(|w| w == [PRINTED, TX]), "{t:02x?}");
    assert!(!t.contains(&TX_PARTS), "{t:02x?}");
    let want = want();
    let want: Vec<&str> = want.iter().map(String::as_str).collect();
    crash_reads_the_same(d, &s.db(), &READS, &want);
}

/// The kind of each part of the log's one transaction-parts record.
fn part_kinds(db: &std::path::Path) -> Vec<u8> {
    let (_, p) = records(db)
        .into_iter()
        .find(|(t, _)| *t == TX_PARTS)
        .expect("a transaction-parts record");
    let word = |at: usize| u32::from_le_bytes(p[at..at + 4].try_into().unwrap()) as usize;
    let mut at = 4;
    let mut kinds = Vec::new();
    for _ in 0..word(0) {
        kinds.push(p[at]);
        at += 1;
        at += 4 + word(at);
        at += 4 + word(at);
    }
    assert_eq!(at, p.len());
    kinds
}

#[test]
fn printed_and_verbatim_statements_of_one_transaction_each_read_their_own_way() {
    let s = Scratch::new("mixed");
    let mut d = open(&s.db());
    run(
        &mut d,
        &[MYSQL, "CREATE TABLE n (a int, s varchar(10))", "BEGIN"],
    );
    run(&mut d, &[r#"INSERT INTO n VALUES (2, "q\"")"#]);
    let st = d.prepare("INSERT INTO n VALUES ($1, $2)").unwrap();
    d.execute_prepared(&st, &[Value::Int(3), Value::Text(r"a\b".into())])
        .unwrap();
    run(&mut d, &[r"INSERT INTO n VALUES (4, 'c\'d')", "COMMIT"]);
    assert_eq!(part_kinds(&s.db()), [0, 1, 0]);
    let reads = ["SELECT a, s FROM n ORDER BY a"];
    crash_reads_the_same(d, &s.db(), &reads, &["2|q\"\n3|a\\b\n4|c'd"]);
}

/// A printed statement reads a view a MySQL session made as the
/// statement read it when it ran.
#[test]
fn a_printed_statement_leaves_stored_text_to_the_session() {
    let s = Scratch::new("stored");
    let mut d = open(&s.db());
    run(
        &mut d,
        &["CREATE TABLE n (id serial, a int, s varchar(10))"],
    );
    run(&mut d, &[MYSQL, r#"CREATE VIEW v AS SELECT "x\"y" AS s"#]);
    run(&mut d, &["CREATE TABLE c AS SELECT 7 AS a, s FROM v"]);
    let ins = d
        .prepare("INSERT INTO n (a, s) SELECT $1, s FROM v")
        .unwrap();
    d.execute_prepared(&ins, &[Value::Int(5)]).unwrap();
    let log = records(&s.db());
    assert!(log.windows(3).any(|records| {
        records[0].0 == PRINTED
            && records[1].0 == 0x05
            && records[2].0 == TEXT
            && records[2].1.starts_with(b"INSERT INTO n")
    }));
    let schema = read(&mut d, "SHOW CREATE TABLE c");
    assert!(schema.starts_with("c|CREATE TABLE "), "{schema}");
    let reads = [
        "SELECT a, s FROM n",
        "SELECT a, s FROM c",
        "SHOW CREATE TABLE c",
    ];
    crash_reads_the_same(d, &s.db(), &reads, &["5|x\"y", "7|x\"y", &schema]);
}

/// A statement a trigger's function runs with EXECUTE, under a printed
/// statement of a MySQL session, reads as it read when it ran: that text
/// is read in PostgreSQL's spelling there (a backslash is a character).
#[test]
fn a_printed_statement_firing_dynamic_text_reads_back_after_a_crash() {
    let s = Scratch::new("dynamic");
    let mut d = open(&s.db());
    run(
        &mut d,
        &[
            "CREATE TABLE k (a int, s varchar(10))",
            "INSERT INTO k VALUES (1, 'o')",
            "CREATE TABLE seen (s varchar(10))",
            r"CREATE FUNCTION note() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
              EXECUTE 'INSERT INTO seen VALUES (''b\q'')'; RETURN NEW; END $$",
            "CREATE TRIGGER t AFTER UPDATE ON k FOR EACH ROW EXECUTE FUNCTION note()",
            MYSQL,
        ],
    );
    let st = d.prepare("UPDATE k SET s = $1 WHERE a = $2").unwrap();
    d.execute_prepared(&st, &[Value::Text(r"a\b".into()), Value::Int(1)])
        .unwrap();
    assert_logged(&s.db(), &[PRINTED, TEXT]);
    let reads = ["SELECT a, s FROM k", "SELECT s FROM seen"];
    crash_reads_the_same(d, &s.db(), &reads, &["1|a\\b", "b\\q"]);
}
