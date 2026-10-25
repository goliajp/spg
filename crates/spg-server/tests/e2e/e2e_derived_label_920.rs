//! 9.2.0 — a column of a derived table keeps the name the derived table
//! gives it: `select x.uid from (select userid as uid from u) x` answers a
//! column `uid`, under MySQL 9.7.2 as under PostgreSQL 18.6. SPG folded
//! the plain derived table into its base table and answered `userid`,
//! which the MySQL wire sends as it is (9.1.0 alike).

use crate::e2e_mysqlwire_query::{auth_open_mode, column_names, exec_ok, spawn};

#[test]
fn a_derived_tables_column_keeps_its_name() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create table u (userid int, name text)");
    exec_ok(&mut s, "insert into u values (2, 'b'), (1, 'a')");
    for (sql, want) in [
        (
            "select x.uid from (select userid as uid from u) x",
            &["uid"][..],
        ),
        ("select uid from (select userid as uid from u) x", &["uid"]),
        (
            "select x.uid, x.nm from (select userid as uid, name as nm from u) x",
            &["uid", "nm"],
        ),
        (
            "select x.uid from (select userid as uid from u where userid > 0) x",
            &["uid"],
        ),
        (
            "select x.uid as k from (select userid as uid from u) x",
            &["k"],
        ),
    ] {
        assert_eq!(column_names(&mut s, sql), want, "{sql}");
    }
}
