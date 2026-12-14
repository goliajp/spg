//! The column a table created from a SELECT gets for a regexp_substr or
//! regexp_replace result, as MySQL 9.7.4 makes it: a VARCHAR or VARBINARY
//! up to 512 characters or bytes, then a TEXT or BLOB up to 65535 bytes,
//! then a LONGTEXT or LONGBLOB, a MEDIUMTEXT when read through a derived
//! table or a view; and the bytes it holds.

use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

const COLUMNS: &str = "v varchar(9), l varchar(20) CHARACTER SET latin1, \
     lw varchar(20000) CHARACTER SET latin1, c5 char(5), tt tinytext, tx text, \
     vb varbinary(9), b4 binary(4), bl blob, n int, bi bigint, nu int unsigned, n3 int(3)";

/// The expression, the table it reads, its column as SHOW CREATE TABLE
/// writes it, and the hex of the one row's value.
const DIRECT: &[(&str, &str, &str, Option<&str>)] = &[
    (
        "regexp_substr(v,'b')",
        "t",
        "`a` varchar(9) DEFAULT NULL",
        Some("62"),
    ),
    (
        "regexp_substr(l,'b')",
        "t",
        "`a` varchar(20) CHARACTER SET latin1 DEFAULT NULL",
        Some("62"),
    ),
    (
        "regexp_substr(lw,'b')",
        "t",
        "`a` text CHARACTER SET latin1",
        Some("62"),
    ),
    (
        "regexp_substr(tt,'b')",
        "t",
        "`a` varchar(255) DEFAULT NULL",
        Some("62"),
    ),
    ("regexp_substr(tx,'b')", "t", "`a` longtext", Some("62")),
    ("regexp_substr(tx,b4)", "t", "`a` blob", None),
    (
        "regexp_substr(vb,X'62')",
        "t",
        "`a` varbinary(9) DEFAULT NULL",
        Some("62"),
    ),
    (
        "regexp_substr(b4,'b')",
        "t",
        "`a` varbinary(4) DEFAULT NULL",
        Some("62"),
    ),
    (
        "regexp_substr(b4,b4)",
        "t",
        "`a` varbinary(4) DEFAULT NULL",
        Some("62000000"),
    ),
    ("regexp_substr(bl,'b')", "t", "`a` blob", Some("62")),
    (
        "regexp_substr(n,'b')",
        "t",
        "`a` varchar(11) DEFAULT NULL",
        None,
    ),
    (
        "regexp_substr(n,NULL)",
        "t",
        "`a` varchar(11) CHARACTER SET latin1 DEFAULT NULL",
        None,
    ),
    (
        "regexp_substr(n,X'62')",
        "t",
        "`a` varbinary(11) DEFAULT NULL",
        None,
    ),
    (
        "regexp_substr('abc','b')",
        "t",
        "`a` varchar(3) DEFAULT NULL",
        Some("62"),
    ),
    (
        "regexp_substr('abc',b4)",
        "t",
        "`a` varbinary(12) DEFAULT NULL",
        None,
    ),
    (
        "regexp_substr(NULL,'b')",
        "t",
        "`a` varchar(0) DEFAULT NULL",
        None,
    ),
    (
        "regexp_substr(NULL,NULL)",
        "t",
        "`a` varbinary(0) DEFAULT NULL",
        None,
    ),
    (
        "regexp_substr(CONCAT(v,'x'),'b')",
        "t",
        "`a` varchar(10) DEFAULT NULL",
        Some("62"),
    ),
    (
        "regexp_substr(UNHEX('62'),X'62')",
        "t",
        "`a` varbinary(4) DEFAULT NULL",
        Some("62"),
    ),
    (
        "regexp_replace(v,'b','X')",
        "t",
        "`a` longtext",
        Some("615863"),
    ),
    (
        "regexp_replace(l,'b','X')",
        "t",
        "`a` longtext CHARACTER SET latin1",
        Some("615863"),
    ),
    (
        "regexp_replace(v,b4,'X')",
        "t",
        "`a` longblob",
        Some("616263"),
    ),
    (
        "regexp_replace(nvb,X'62',X'58')",
        "tnn",
        "`a` longblob NOT NULL",
        Some("615863"),
    ),
    (
        "regexp_substr(v512,'b')",
        "tg",
        "`a` varchar(512) DEFAULT NULL",
        Some("62"),
    ),
    ("regexp_substr(v513,'b')", "tg", "`a` text", Some("62")),
    ("regexp_substr(v4000,'b')", "tg", "`a` text", Some("62")),
    (
        "regexp_substr(vb512,b4)",
        "tg",
        "`a` varbinary(512) DEFAULT NULL",
        None,
    ),
    ("regexp_substr(vb513,b4)", "tg", "`a` blob", None),
    ("regexp_substr(mt,b4)", "tg", "`a` longblob", None),
];

/// Read by name through a derived table and through a view.
const DERIVED: &[(&str, &str, Option<&str>)] = &[
    ("regexp_substr(tx,'b')", "`a` mediumtext", Some("62")),
    (
        "regexp_substr(v,'b')",
        "`a` varchar(9) DEFAULT NULL",
        Some("62"),
    ),
    (
        "regexp_substr(vb,X'62')",
        "`a` varbinary(9) DEFAULT NULL",
        Some("62"),
    ),
    (
        "regexp_substr(b4,'b')",
        "`a` varbinary(4) DEFAULT NULL",
        Some("62"),
    ),
    ("regexp_replace(v,'b','X')", "`a` longtext", Some("615863")),
    ("regexp_replace(v,b4,'X')", "`a` longblob", Some("616263")),
];

fn open(db: &str) -> (crate::common::ChildGuard, TcpStream) {
    let (guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, db);
    exec_ok(&mut s, "SET NAMES utf8mb4 COLLATE utf8mb4_0900_ai_ci");
    exec_ok(&mut s, &format!("CREATE TABLE t ({COLUMNS})"));
    exec_ok(&mut s, &format!("CREATE TABLE te ({COLUMNS})"));
    for sql in [
        "INSERT INTO t VALUES ('abc', 'abc', 'abc', 'abc', 'abc', 'abc', 'abc', 'b', 'abc', \
         12, 12, 12, 12)",
        "CREATE TABLE tnn (nvb varbinary(9) NOT NULL)",
        "INSERT INTO tnn VALUES ('abc')",
        "CREATE TABLE tg (v512 varchar(512), v513 varchar(513), v4000 varchar(4000), \
         vb512 varbinary(512), vb513 varbinary(513), mt mediumtext, b4 binary(4))",
        "INSERT INTO tg VALUES ('abc', 'abc', 'abc', 'abc', 'abc', 'abc', 'b')",
        "CREATE TABLE tn (k int, d int NOT NULL DEFAULT 7)",
        "INSERT INTO tn VALUES (12, 5)",
        "CREATE TABLE tz (k int)",
        "INSERT INTO tz VALUES (12)",
    ] {
        exec_ok(&mut s, sql);
    }
    (guard, s)
}

/// Each column of `table` as SHOW CREATE TABLE writes it.
fn written(s: &mut TcpStream, table: &str) -> Vec<String> {
    let rows = query_rows(s, &format!("SHOW CREATE TABLE {table}"));
    let body = rows[0][1].clone().unwrap();
    (body.lines())
        .map(|l| l.trim().trim_end_matches(','))
        .filter(|l| l.starts_with('`'))
        .map(String::from)
        .collect()
}

/// `a`'s line in `table`, and the hex of its value in its one row.
fn made(s: &mut TcpStream, table: &str) -> (String, Option<String>) {
    let line = written(s, table).into_iter().find(|l| l.starts_with("`a`"));
    let hex = query_rows(s, &format!("SELECT hex(a) FROM {table}"));
    (line.unwrap(), hex.first().and_then(|r| r[0].clone()))
}

#[test]
fn mysql_regexp_results_make_mysql_s_columns() {
    let (_guard, mut s) = open("regexp_ctas");
    for (i, (e, from, line, hex)) in DIRECT.iter().enumerate() {
        exec_ok(
            &mut s,
            &format!("CREATE TABLE c{i} AS SELECT {e} a FROM {from}"),
        );
        let want = ((*line).to_string(), hex.map(String::from));
        assert_eq!(made(&mut s, &format!("c{i}")), want, "{e}");
        if *from == "t" {
            // an empty table makes the same column
            exec_ok(
                &mut s,
                &format!("CREATE TABLE ce{i} AS SELECT {e} a FROM te"),
            );
            assert_eq!(made(&mut s, &format!("ce{i}")), (want.0, None), "{e} empty");
        }
    }
    for (i, (e, line, hex)) in DERIVED.iter().enumerate() {
        let want = ((*line).to_string(), hex.map(String::from));
        let sql = format!("CREATE TABLE cd{i} AS SELECT a FROM (SELECT {e} a FROM t) d");
        exec_ok(&mut s, &sql);
        assert_eq!(made(&mut s, &format!("cd{i}")), want, "{sql}");
        exec_ok(&mut s, &format!("CREATE VIEW vv{i} AS SELECT {e} a FROM t"));
        exec_ok(
            &mut s,
            &format!("CREATE TABLE cv{i} AS SELECT a FROM vv{i}"),
        );
        assert_eq!(made(&mut s, &format!("cv{i}")), want, "{e} through a view");
    }
}

/// A `*` expanded into the table's columns leaves them as they were and
/// the regexp result beside them makes its own column. One left as it is
/// keeps every column as SPG made it, so none takes the type of the item
/// beside it: MySQL makes `r` varchar(9) there, SPG text.
#[test]
fn mysql_regexp_results_make_mysql_s_columns_under_a_star() {
    let (_guard, mut s) = open("regexp_ctas_star");
    let sql = "CREATE TABLE s6 AS SELECT *, regexp_substr(v, 'b') r FROM (SELECT v, n FROM t) d";
    exec_ok(&mut s, sql);
    assert_eq!(
        written(&mut s, "s6")[..2],
        ["`v` varchar(9) DEFAULT NULL", "`n` int DEFAULT NULL"]
    );
    for (table, sql) in [
        ("s3", "SELECT *, regexp_substr(v, 'b') r FROM t"),
        (
            "cj",
            "SELECT *, regexp_substr(v, 'b') r FROM (tn JOIN t ON tn.k = t.n)",
        ),
        (
            "cu",
            "SELECT *, regexp_substr(v, 'b') r FROM (tn JOIN t ON tn.k = t.n) NATURAL JOIN tz",
        ),
    ] {
        exec_ok(&mut s, &format!("CREATE TABLE {table} AS {sql}"));
        let columns = written(&mut s, table);
        assert_eq!(
            columns.last().unwrap(),
            "`r` varchar(9) DEFAULT NULL",
            "{sql}"
        );
        if table != "s3" {
            assert_eq!(columns[1], "`d` int NOT NULL DEFAULT '7'", "{sql}");
        }
    }
}
