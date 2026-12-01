//! 9.2.0 — a MySQL column read through a WITH query names where it is read
//! from, as MySQL 9.7 does: the WITH query's name as its table, and the
//! source table, database and key flags of a column it passes on; one it
//! computes names the WITH query or derived table alone. A table another
//! database holds names that database. SPG named none of a WITH query's
//! columns, and the session's database for `db.t`.

use crate::e2e_mysqlwire_column_origins_920::origins;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, spawn};

#[test]
fn a_with_query_names_where_its_columns_are_read_from() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "co");
    for q in [
        "create database co2",
        "create table co2.t2 (i int not null)",
        "create table t (id int primary key, b int unsigned not null)",
    ] {
        exec_ok(&mut s, q);
    }
    for (sql, want) in [
        (
            "with c as (select id, b from t) select id, b from c",
            &["co.c.t:0x5003", "co.c.t:0x1021"][..],
        ),
        (
            "with c(x, y) as (select id, b + 1 from t) select x, y from c",
            &["co.c.t:0x5003", ".c.:0x0021"][..],
        ),
        (
            "with c as (select * from t) select c.id from c",
            &["co.c.t:0x5003"][..],
        ),
        (
            "select y from (select b + 1 y from t) dt",
            &[".dt.:0x0021"][..],
        ),
        ("select i from co2.t2", &["co2.t2.t2:0x1001"][..]),
        (
            "with c as (select i from co2.t2) select i from c",
            &["co2.c.t2:0x1001"][..],
        ),
        // a database's own table, not the WITH query of its name
        (
            "with t2 as (select 1 i) select i from co2.t2",
            &["co2.t2.t2:0x1001"][..],
        ),
    ] {
        assert_eq!(origins(&mut s, sql), want, "{sql}");
    }
}
