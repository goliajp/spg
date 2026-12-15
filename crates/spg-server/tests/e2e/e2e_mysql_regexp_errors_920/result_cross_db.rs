//! A view's regexp columns read from another database: MySQL 9.7.4 reads
//! the tables the view names in the view's own database, so its columns
//! are those of the view read there, also when the reading database has a
//! table of the same name with other columns.

use super::result_wire::sent;
use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};

#[test]
fn a_mysql_regexp_view_read_from_another_database_keeps_its_columns() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "CREATE DATABASE regexp_view_home",
        "USE regexp_view_home",
        "SET NAMES utf8mb4 COLLATE utf8mb4_0900_ai_ci",
        "CREATE TABLE t (id int primary key, v varchar(9), bl blob)",
        "INSERT INTO t VALUES (1, 'abc', 'b')",
        "CREATE VIEW vw AS SELECT regexp_substr(v, bl) a, regexp_replace(v, bl, 'X') b FROM t",
        "CREATE VIEW plain AS SELECT id, v, id + 1 n FROM t",
        "CREATE DATABASE regexp_view_away",
        "USE regexp_view_away",
        "CREATE TABLE t (id int, v int, bl int)",
    ] {
        exec_ok(&mut s, sql);
    }
    let a = ("a", (63, 9, 253, 128, 31));
    let b = ("b", (63, 16_777_216, 251, 128, 31));
    sent(&mut s, "SELECT a, b FROM regexp_view_home.vw", &[a, b]);
    sent(
        &mut s,
        "SELECT x.a FROM (SELECT a FROM regexp_view_home.vw) x",
        &[a],
    );
    exec_ok(
        &mut s,
        "CREATE TABLE cv AS SELECT a, b FROM regexp_view_home.vw",
    );
    let shown = query_rows(&mut s, "SHOW CREATE TABLE cv");
    let text = shown[0][1].as_deref().unwrap();
    assert!(
        text.contains("`a` varbinary(9) DEFAULT NULL,\n  `b` longblob\n"),
        "{text}"
    );
    // a column the view only passes on, whose keys are its table's too
    let mut got = defs(&mut s, "SELECT id, v, n FROM regexp_view_home.plain");
    got.extend(defs(&mut s, "SELECT id + 1 m FROM regexp_view_home.plain"));
    let shapes = [
        ("id", 63, 11, 3, 0x5003, 0),
        ("v", 45, 36, 253, 0, 0),
        ("n", 63, 12, 8, 0x81, 0),
        ("m", 63, 12, 8, 0x81, 0),
    ];
    assert_eq!(
        got,
        shapes.map(|(n, cs, len, ty, flags, dec)| (String::from(n), cs, len, ty, flags, dec))
    );
    exec_ok(
        &mut s,
        "CREATE TABLE cp AS SELECT v FROM regexp_view_home.plain",
    );
    let shown = query_rows(&mut s, "SHOW CREATE TABLE cp");
    let text = shown[0][1].as_deref().unwrap();
    assert!(text.contains("`v` varchar(9) DEFAULT NULL\n"), "{text}");
}
