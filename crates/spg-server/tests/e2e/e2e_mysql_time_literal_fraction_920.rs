//! 9.2.0 — a MySQL TIME, TIMESTAMP or DATETIME literal is of the precision
//! its fraction is written with, as in MySQL 9.7: `TIME '05:06:07.5'` reads
//! 05:06:07.5 and stores .500 in a TIME(3). SPG read the literal as a bare
//! TIME, of no fractional digits, and rounded it to 05:06:08 before any
//! column saw it. Only a column of fewer digits rounds it.

use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

fn rows(s: &mut std::net::TcpStream, sql: &str) -> Vec<Vec<String>> {
    query_rows(s, sql)
        .into_iter()
        .map(|r| {
            r.into_iter()
                .map(|v| v.unwrap_or_else(|| "NULL".into()))
                .collect()
        })
        .collect()
}

#[test]
fn a_literal_shows_the_digits_it_was_written_with() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "tlf");
    assert_eq!(
        rows(
            &mut s,
            "select time '05:06:07.5', timestamp '2020-01-02 05:06:07.5', \
             time '05:06:07.123456', timestamp '2020-01-02T05:06:07.25'"
        ),
        [[
            "05:06:07.5",
            "2020-01-02 05:06:07.5",
            "05:06:07.123456",
            "2020-01-02 05:06:07.25"
        ]]
    );
    assert_eq!(
        rows(
            &mut s,
            "select date '2020-01-02', time '05:06:07', time '05:06:07.50', \
             timestamp '2020-01-02 05:06:07.120'"
        ),
        [[
            "2020-01-02",
            "05:06:07",
            "05:06:07.50",
            "2020-01-02 05:06:07.120"
        ]]
    );
    assert_eq!(
        rows(
            &mut s,
            "select time '05:06:07.999999', timestamp '2020-01-02 23:59:59.9', \
             time '-05:06:07.5', cast(time '05:06:07.5' as time), \
             cast(timestamp '2020-01-02 05:06:07.5' as datetime)"
        ),
        [[
            "05:06:07.999999",
            "2020-01-02 23:59:59.9",
            "-05:06:07.5",
            "05:06:08",
            "2020-01-02 05:06:08"
        ]]
    );
}

#[test]
fn a_column_rounds_a_literal_to_its_own_digits() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "tlf");
    for fsp in ["", "(3)", "(6)"] {
        let n = if fsp.is_empty() { "0" } else { &fsp[1..2] };
        exec_ok(
            &mut s,
            &format!("create table t{n} (dt datetime{fsp}, t time{fsp}, ts timestamp{fsp} null)"),
        );
        exec_ok(
            &mut s,
            &format!(
                "insert into t{n} values (timestamp '2020-01-02 05:06:07.5', \
                 time '05:06:07.5', timestamp '2020-01-02 05:06:07.5')"
            ),
        );
    }
    exec_ok(
        &mut s,
        "insert into t3 values (timestamp '2020-01-02 05:06:07.12345', \
         time '05:06:07.12345', timestamp '2020-01-02 05:06:07.12355')",
    );
    exec_ok(
        &mut s,
        "insert into t3 values (date '2020-01-02', time '05:06:07', null)",
    );
    assert_eq!(
        rows(&mut s, "select * from t0"),
        [["2020-01-02 05:06:08", "05:06:08", "2020-01-02 05:06:08"]]
    );
    assert_eq!(
        rows(&mut s, "select * from t3"),
        [
            [
                "2020-01-02 05:06:07.500",
                "05:06:07.500",
                "2020-01-02 05:06:07.500"
            ],
            [
                "2020-01-02 05:06:07.123",
                "05:06:07.123",
                "2020-01-02 05:06:07.124"
            ],
            ["2020-01-02 00:00:00.000", "05:06:07.000", "NULL"],
        ]
    );
    assert_eq!(
        rows(&mut s, "select * from t6"),
        [[
            "2020-01-02 05:06:07.500000",
            "05:06:07.500000",
            "2020-01-02 05:06:07.500000"
        ]]
    );
    assert_eq!(
        rows(
            &mut s,
            "select count(*) from t3 where t = time '05:06:07.5' \
             and dt = timestamp '2020-01-02 05:06:07.5'"
        ),
        [["1"]]
    );
}
