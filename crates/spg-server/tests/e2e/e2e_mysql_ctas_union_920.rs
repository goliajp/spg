//! The columns a MySQL CREATE TABLE … SELECT makes, and a SELECT sends, when
//! they read a UNION in a derived table, as MySQL 9.7.4 makes them: the type
//! every branch fits, as wide as the widest.

use std::net::TcpStream;

use crate::e2e_mysql_ctas_derived_920::{open, written};
use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{exec_ok, query_rows};

const MORE: &[&str] = &[
    "CREATE TABLE tg (w varchar(600), dc decimal(7,3), dt datetime(3), da date, g varchar(5) COLLATE utf8mb4_bin)",
    "INSERT INTO tg VALUES ('abc', 1.5, '2024-01-02 03:04:05.678', '2024-01-02', 'abc')",
];

/// The SELECT and each column SHOW CREATE TABLE writes.
const SHAPES: &[(&str, &[&str])] = &[
    (
        "SELECT a FROM (SELECT regexp_substr(v,'b') a FROM t UNION SELECT v FROM t) d",
        &["`a` varchar(9) DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT v a FROM t UNION ALL SELECT regexp_substr(l,'b') FROM t) d",
        &["`a` varchar(20) DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT l a FROM t UNION ALL SELECT nu FROM t) d",
        &["`a` varchar(20) CHARACTER SET latin1 DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT nu a FROM t UNION ALL SELECT v FROM t) d",
        &["`a` varchar(10) DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT b4 a FROM t UNION ALL SELECT v FROM t) d",
        &["`a` varbinary(36) DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT n a FROM t UNION ALL SELECT nu FROM t) d",
        &["`a` bigint DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT b4 a FROM t UNION ALL SELECT b4 FROM t) d",
        &["`a` binary(4) DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT e a FROM ty UNION ALL SELECT NULL) d",
        &["`a` enum('a','b') DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT e a FROM ty UNION ALL SELECT e FROM ty) d",
        &["`a` varchar(1) NOT NULL DEFAULT ''"],
    ),
    (
        "SELECT a FROM (SELECT NULL a UNION ALL SELECT NULL) d",
        &["`a` varbinary(0) DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT v a FROM t UNION ALL SELECT tt FROM t) d",
        &["`a` text"],
    ),
    (
        "SELECT a FROM (SELECT vb a FROM t UNION ALL SELECT tx FROM t) d",
        &["`a` mediumblob"],
    ),
    (
        "SELECT a FROM (SELECT w a FROM tg UNION ALL SELECT v FROM t) d",
        &["`a` text"],
    ),
    (
        "SELECT a FROM (SELECT dc a FROM tg UNION ALL SELECT n FROM t) d",
        &["`a` decimal(13,3) DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT dc a FROM tg UNION ALL SELECT n FROM t UNION ALL SELECT v FROM t) d",
        &["`a` varchar(11) DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT da a FROM tg UNION ALL SELECT dt FROM tg) d",
        &["`a` datetime(3) DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT v a FROM t UNION ALL SELECT g FROM tg) d",
        &["`a` varchar(9) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT k a FROM tn INTERSECT SELECT k FROM tn WHERE k = 0 UNION ALL SELECT d FROM tn) x",
        &["`a` int DEFAULT NULL"],
    ),
    (
        "SELECT a FROM (SELECT k a FROM tz INTERSECT SELECT d + 7 FROM tn) x",
        &["`a` bigint NOT NULL DEFAULT '0'"],
    ),
    (
        "SELECT a FROM (SELECT d a FROM tn EXCEPT SELECT k FROM tz) x",
        &["`a` int NOT NULL DEFAULT '0'"],
    ),
    (
        "SELECT a FROM (SELECT v a FROM t UNION ALL (SELECT v FROM t UNION ALL SELECT l FROM t)) d",
        &["`a` varchar(20) DEFAULT NULL"],
    ),
    (
        "SELECT q, p FROM (SELECT * FROM tn UNION ALL SELECT n, nu FROM t) AS d (p, q)",
        &["`q` bigint DEFAULT NULL", "`p` int DEFAULT NULL"],
    ),
    (
        "SELECT a FROM tz LEFT JOIN (SELECT d a FROM tn UNION ALL SELECT d FROM tn) x ON tz.k = 0",
        &["`a` int DEFAULT '0'"],
    ),
    (
        "SELECT c FROM tz LEFT JOIN (SELECT count(*) c FROM tn) x ON tz.k = 0",
        &["`c` bigint DEFAULT '0'"],
    ),
    (
        "SELECT c FROM tz LEFT JOIN (SELECT 1 c) x ON tz.k = 0",
        &["`c` int DEFAULT '0'"],
    ),
];

/// Makes a table of each SELECT and compares its columns.
pub(crate) fn check(s: &mut TcpStream, shapes: &[(&str, &[&str])]) {
    let mut wrong = Vec::new();
    for (i, (sql, columns)) in shapes.iter().enumerate() {
        exec_ok(s, &format!("CREATE TABLE x{i} AS {sql}"));
        let made = written(s, &format!("x{i}"));
        if made != *columns {
            wrong.push(format!("{sql}\n  made {made:?}\n  not  {columns:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_union_s_column_holds_every_branch() {
    let (_guard, mut s) = open("ctas_branches");
    for sql in MORE {
        exec_ok(&mut s, sql);
    }
    check(&mut s, SHAPES);
    // the rows are in the type too
    for (table, rows) in [
        ("x13", ["1.500", "12.000"]),
        (
            "x15",
            ["2024-01-02 00:00:00.000", "2024-01-02 03:04:05.678"],
        ),
    ] {
        let held = query_rows(&mut s, &format!("SELECT a FROM {table} ORDER BY a"));
        assert_eq!(held, rows.map(|r| [Some(r.to_string())]), "{table}");
    }
}

/// A regexp result is sent with its own length and no decimals where a
/// stored column is the other branch, and an integer as the type both fit.
#[test]
fn a_select_sends_a_union_s_column_as_the_type_every_branch_fits() {
    let (_guard, mut s) = open("ctas_branches_wire");
    for (sql, want) in [
        (
            "SELECT a FROM (SELECT regexp_substr(v,'b') a FROM t UNION SELECT v FROM t) d",
            (36, 253, 0),
        ),
        (
            "SELECT a FROM (SELECT v a FROM t UNION ALL SELECT l FROM t) d",
            (80, 253, 0),
        ),
        (
            "SELECT a FROM (SELECT n a FROM t UNION ALL SELECT nu FROM t) d",
            (11, 8, 0),
        ),
    ] {
        let (_, _, length, code, _, decimals) = defs(&mut s, sql).remove(0);
        assert_eq!((length, code, decimals), want, "{sql}");
    }
}
