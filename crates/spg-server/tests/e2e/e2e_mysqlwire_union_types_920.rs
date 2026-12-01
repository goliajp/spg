//! 9.2.0 — a MySQL UNION's columns, as MySQL 9.7 types and prints them.
//! Numbers merge as COALESCE merges them: a DECIMAL to the widest integer
//! part and scale of its branches, every value printed at that scale (`3`
//! beside a DECIMAL(5,2) is `3.00`); an integer to the wider type, as long
//! as its longest branch; a DOUBLE at 23. No number is BINARY, a constant
//! included, and a column is NOT NULL when every branch is. A number beside
//! a string is read as a string. SPG sent every DECIMAL at length 2 without
//! padding its values, an INT UNSIGNED beside an INT at 20, kept a
//! constant's BINARY, and refused a number beside a string ("UNION types
//! numeric and character varying cannot be matched").

use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

fn rows(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    (query_rows(s, sql).into_iter())
        .map(|r| r[0].clone().unwrap_or_else(|| "NULL".into()))
        .collect()
}

#[test]
fn a_union_merges_its_branches_as_mysql_does() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "ut");
    exec_ok(
        &mut s,
        "create table t (i int not null, a decimal(5,2), b decimal(8,4), f double, \
         s varchar(3), ti tinyint, u int unsigned)",
    );
    exec_ok(
        &mut s,
        "insert into t values (3, 1.5, 2.25, 0.5, 'x', 1, 7)",
    );
    // type, length, decimals, NOT NULL and BINARY
    for (sql, want, values) in [
        (
            "select i from t union select a from t",
            (246, 14, 2, 0),
            &["3.00", "1.50"][..],
        ),
        (
            "select a from t union all select b from t",
            (246, 10, 4, 0),
            &["1.5000", "2.2500"][..],
        ),
        (
            "select i from t union all select 1.5",
            (246, 13, 1, 1),
            &["3.0", "1.5"][..],
        ),
        (
            "select 1 union select 2.5",
            (246, 4, 1, 1),
            &["1.0", "2.5"][..],
        ),
        (
            "select i from t union all select f from t",
            (5, 23, 31, 0),
            &["3", "0.5"][..],
        ),
        (
            "select f from t union all select f from t",
            (5, 23, 31, 0),
            &["0.5", "0.5"][..],
        ),
        (
            "select u from t union all select i from t",
            (8, 11, 0, 0),
            &["7", "3"][..],
        ),
        (
            "select ti from t union all select u from t",
            (8, 10, 0, 0),
            &["1", "7"][..],
        ),
        (
            "select i + 0 from t union all select i from t",
            (8, 12, 0, 1),
            &["3", "3"][..],
        ),
        ("select 1 union all select 2", (8, 2, 0, 1), &["1", "2"][..]),
        (
            "select i from t union all select null",
            (3, 11, 0, 0),
            &["3", "NULL"][..],
        ),
        (
            "select i from t union all select 'abc'",
            (253, 0, 0, 1),
            &["3", "abc"][..],
        ),
        (
            "select a from t union all select s from t",
            (253, 0, 0, 0),
            &["1.50", "x"][..],
        ),
    ] {
        let d = &defs(&mut s, sql)[0];
        // a string's length is not settled here
        let len = if d.3 == 253 { 0 } else { d.2 };
        assert_eq!((d.3, len, d.5, d.4 & 0x81), want, "{sql}");
        assert_eq!(rows(&mut s, sql), values, "{sql}");
    }
    assert_eq!(rows(&mut s, "select 1 union select '1'"), ["1"]);
    // a date or a boolean beside a string is a string too
    assert_eq!(
        rows(&mut s, "select date'2020-01-02' union all select 'x'"),
        ["2020-01-02", "x"]
    );
    assert_eq!(rows(&mut s, "select true union all select 'x'"), ["1", "x"]);
}
