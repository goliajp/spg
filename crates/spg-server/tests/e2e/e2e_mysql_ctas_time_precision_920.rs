//! 9.2.0 — the column a bare `CAST(x AS DATETIME)` or `CAST(x AS TIME)`
//! makes in a MySQL session's CREATE TABLE … SELECT: no digits of a second,
//! as MySQL 9.7.4 declares it, so a later INSERT rounds and CHECKSUM TABLE
//! gives the number of the declared column.

use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, query_scalar, spawn};

fn checksum(s: &mut TcpStream, table: &str) -> String {
    let row = query_rows(s, &format!("CHECKSUM TABLE {table}")).remove(0);
    row[1].clone().unwrap()
}

fn run(s: &mut TcpStream, all: &[&str]) {
    for sql in all {
        exec_ok(s, sql);
    }
}

#[test]
fn a_bare_cast_makes_a_column_of_whole_seconds() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for (ty, value, later, kept) in [
        (
            "DATETIME",
            "2026-01-01 00:00:00",
            "2026-01-01 00:00:01.4",
            "2026-01-01 00:00:01",
        ),
        ("TIME", "01:02:03", "01:02:04.4", "01:02:04"),
    ] {
        run(
            &mut s,
            &[
                &format!("CREATE TABLE declared (a {ty})"),
                &format!("INSERT INTO declared VALUES ('{value}')"),
                &format!("CREATE TABLE made AS SELECT CAST('{value}' AS {ty}) AS a"),
            ],
        );
        assert_eq!(
            checksum(&mut s, "made"),
            checksum(&mut s, "declared"),
            "{ty}"
        );
        for table in ["made", "declared"] {
            exec_ok(&mut s, &format!("INSERT INTO {table} VALUES ('{later}')"));
        }
        let stored = format!("SELECT count(*) FROM made WHERE a = '{kept}'");
        assert_eq!(query_scalar(&mut s, &stored), "1", "{ty}");
        assert_eq!(
            query_scalar(&mut s, "SELECT max(a) FROM made"),
            kept,
            "{ty}"
        );
        assert_eq!(
            checksum(&mut s, "made"),
            checksum(&mut s, "declared"),
            "{ty}"
        );
        run(&mut s, &["DROP TABLE made", "DROP TABLE declared"]);
    }
}

#[test]
fn a_fraction_the_query_gives_is_kept() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    run(
        &mut s,
        &[
            "CREATE TABLE literal AS SELECT TIMESTAMP '2026-01-01 00:00:00.5' AS a",
            "CREATE TABLE src (d VARCHAR(30), six DATETIME(6))",
            "INSERT INTO src VALUES ('2026-01-01 00:00:00', '2026-01-02 00:00:00')",
            "CREATE TABLE both_ways AS SELECT CAST(d AS DATETIME) AS a FROM src \
             UNION ALL SELECT six FROM src",
            "INSERT INTO both_ways VALUES ('2026-01-03 00:00:00.4')",
        ],
    );
    let microseconds = |table: &str| format!("SELECT max(MICROSECOND(a)) FROM {table}");
    assert_eq!(query_scalar(&mut s, &microseconds("literal")), "500000");
    assert_eq!(query_scalar(&mut s, &microseconds("both_ways")), "400000");
}

/// `CAST(NOW(6) AS DATETIME)` keeps its fraction of a second here, where
/// MySQL drops it; a column that holds one is not made a DATETIME, so what
/// is inserted later keeps its fraction too.
#[test]
fn a_bare_cast_that_kept_a_fraction_makes_no_whole_second_column() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    let made = (0..5)
        .find(|_| {
            run(
                &mut s,
                &[
                    "DROP TABLE IF EXISTS now6",
                    "CREATE TABLE now6 AS SELECT CAST(NOW(6) AS DATETIME) AS a",
                ],
            );
            query_scalar(&mut s, "SELECT MICROSECOND(a) FROM now6") != "0"
        })
        .is_some();
    assert!(made, "NOW(6) gave whole seconds five times");
    exec_ok(&mut s, "INSERT INTO now6 VALUES ('2026-01-03 00:00:00.4')");
    let inserted = "SELECT MICROSECOND(a) FROM now6 WHERE a < '2026-01-04'";
    assert_eq!(query_scalar(&mut s, inserted), "400000");
}
