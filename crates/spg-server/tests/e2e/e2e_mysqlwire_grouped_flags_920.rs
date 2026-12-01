//! 9.2.0 — the flags of a grouped query's columns, as MySQL 9.7 sends them.
//! MySQL reads a grouped query's keys and aggregates back from a temporary
//! table: a key column is as NOT NULL as its column, MAX and MIN of a
//! column keep its NO_DEFAULT_VALUE, and an expression over the keys alone
//! (`g + 1`) is no BINARY number. AVG is computed as the groups are read,
//! so it stays BINARY, as does anything computed over an aggregate. A
//! DISTINCT of aggregates over no groups is one row, read directly, so its
//! numbers stay BINARY. SPG sent the key nullable, MAX and MIN without
//! NO_DEFAULT_VALUE, `g + 1` and AVG the other way round, and the DISTINCT
//! aggregates as read back.

use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, spawn};

/// NOT NULL, UNSIGNED, BINARY and NO_DEFAULT_VALUE.
const SHOWN: u16 = 0x1000 | 0x80 | 0x20 | 0x01;

#[test]
fn a_grouped_query_flags_its_columns_as_mysql_does() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "gf");
    exec_ok(
        &mut s,
        "create table t (g int not null, i int not null, j int, k int not null default 3, \
         u int unsigned not null, p int primary key, d decimal(5,2) not null)",
    );
    for (sql, want) in [
        (
            "select max(i), min(j), max(k), max(u), max(p) from t",
            &[0x80, 0x80, 0x80, 0xa0, 0x80][..],
        ),
        (
            "select max(i), min(j), max(k), max(u), max(p), max(d) from t group by g",
            &[0x1000, 0, 0, 0x1020, 0x1000, 0x1000][..],
        ),
        (
            "select g, i, sum(i), count(*), avg(i), j from t group by g, i, j",
            &[0x1001, 0x1001, 0, 0x01, 0x80, 0][..],
        ),
        (
            "select g + 1, max(i) + 1, avg(i) + 1 from t group by g",
            &[0x01, 0x80, 0x80][..],
        ),
        (
            "select distinct max(i), avg(i), sum(i) from t",
            &[0x80, 0x80, 0x80][..],
        ),
        // a constant is no key; a subquery reading a column is not MAX or MIN of it
        (
            "select 1 + 1, (select i from t limit 1), abs(g) from t group by g",
            &[0x81, 0x80, 0x01][..],
        ),
    ] {
        let flags: Vec<u16> = (defs(&mut s, sql).into_iter())
            .map(|(_, _, _, _, flags, _)| flags & SHOWN)
            .collect();
        assert_eq!(flags, want, "{sql}");
    }
    // a subquery does not keep an expression over the keys from being one
    let sub = defs(&mut s, "select g + (select 1) from t group by g");
    assert_eq!(sub[0].4 & 0x80, 0, "g + (select 1) is no BINARY number");
}
