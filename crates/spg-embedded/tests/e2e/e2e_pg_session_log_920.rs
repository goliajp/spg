//! 9.2.0 — the embedded log of a default PostgreSQL session is what
//! releases before this one wrote.

use crate::e2e_mysql_session_replay_920::{
    MYSQL, PRINTED, SESSION, Scratch, TEXT, TX, TX_PARTS, crash_reads_the_same, open, records, run,
    types,
};
use spg_embedded::Value;
use std::path::Path;

/// Each record but the inputs and version records, which hold the clock
/// and the release: its type, and its text when it is a text record.
fn texts(db: &Path) -> Vec<(u8, String)> {
    records(db)
        .into_iter()
        .filter(|(t, _)| ![0x05, 0x15].contains(t))
        .map(|(t, p)| match t {
            TEXT | TX => (t, String::from_utf8(p).unwrap()),
            _ => (t, String::new()),
        })
        .collect()
}

/// A default PostgreSQL session writes what releases before this one
/// wrote, byte for byte; so does a MySQL session whose writes are all
/// rows. A session with another search path names it for a printed text
/// too, which it reads as printed.
#[test]
fn a_postgres_session_writes_no_session_record() {
    let s = Scratch::new("pg");
    let db = s.db();
    let mut d = open(&db);
    run(
        &mut d,
        &[
            "CREATE TABLE p (a int PRIMARY KEY, s text)",
            "CREATE TABLE k (a int, s text)",
            "INSERT INTO p VALUES (1, 'a''b')",
            "INSERT INTO k VALUES (1, 'x')",
            "UPDATE k SET s = 'y' WHERE a = 1",
            "BEGIN",
            "INSERT INTO p VALUES (2, 'c')",
            "UPDATE k SET s = 'z'",
            "COMMIT",
        ],
    );
    let ins = d.prepare("INSERT INTO k VALUES ($1, $2)").unwrap();
    let upd = d.prepare("UPDATE k SET s = $1 WHERE a = $2").unwrap();
    d.execute_prepared(&ins, &[Value::Int(2), Value::Text("q\"t".into())])
        .unwrap();
    d.execute_prepared(&upd, &[Value::Text("it's".into()), Value::Int(1)])
        .unwrap();
    run(&mut d, &["BEGIN"]);
    d.execute_prepared(&ins, &[Value::Int(3), Value::Text(r"a\b".into())])
        .unwrap();
    run(
        &mut d,
        &[
            "COMMIT",
            "BEGIN",
            "DECLARE c CURSOR FOR SELECT a FROM k ORDER BY a",
        ],
    );
    run(
        &mut d,
        &[
            "FETCH c",
            "UPDATE k SET s = 'w' WHERE CURRENT OF c",
            "COMMIT",
        ],
    );
    let t = types(&db);
    for no in [SESSION, PRINTED, TX_PARTS] {
        assert!(!t.contains(&no), "{no:#04x} in {t:02x?}");
    }
    let got = texts(&db);
    let got: Vec<(u8, &str)> = got.iter().map(|(t, s)| (*t, s.as_str())).collect();
    assert_eq!(got, PG_RECORDS_282B0565D);
    drop(d);

    let s = Scratch::new("pg-path");
    let db = s.db();
    let mut d = open(&db);
    run(&mut d, &["CREATE SCHEMA s1", "SET search_path = s1"]);
    run(&mut d, &["CREATE TABLE k (a int, s text)"]);
    let ins = d.prepare("INSERT INTO k VALUES ($1, $2)").unwrap();
    d.execute_prepared(&ins, &[Value::Int(1), Value::Text(r"a\b".into())])
        .unwrap();
    let t = types(&db);
    assert!(t.contains(&SESSION) && !t.contains(&PRINTED), "{t:02x?}");
    crash_reads_the_same(d, &db, &["SELECT a, s FROM s1.k"], &["1|a\\b"]);

    let s = Scratch::new("mysql-rows");
    let db = s.db();
    let mut d = open(&db);
    run(
        &mut d,
        &["CREATE TABLE p (a int PRIMARY KEY, s text)", MYSQL],
    );
    run(
        &mut d,
        &[
            r"INSERT INTO p VALUES (1, 'a\'b')",
            "INSERT INTO p VALUES (2, 'c')",
        ],
    );
    let t = types(&db);
    for no in [SESSION, PRINTED, TX_PARTS] {
        assert!(!t.contains(&no), "{no:#04x} in {t:02x?}");
    }
}

/// What 282b0565d logged for the default session's writes above (rows
/// records, `0x16`, by type alone).
const PG_RECORDS_282B0565D: &[(u8, &str)] = &[
    (TEXT, "CREATE TABLE p (a int PRIMARY KEY, s text)"),
    (TEXT, "CREATE TABLE k (a int, s text)"),
    (0x16, ""),
    (0x16, ""),
    (TEXT, "UPDATE k SET s = 'y' WHERE a = 1"),
    (TX, "INSERT INTO p VALUES (2, 'c');\nUPDATE k SET s = 'z'"),
    (0x16, ""),
    (TEXT, "UPDATE k SET s = 'it''s' WHERE (a = 1)"),
    (TX, "INSERT INTO k VALUES (3, 'a\\b')"),
    (
        TX,
        "DECLARE c CURSOR FOR SELECT a FROM k ORDER BY a;\nFETCH c;\n\
         UPDATE k SET s = 'w' WHERE (k.ctid = '(0,5)')",
    ),
];
