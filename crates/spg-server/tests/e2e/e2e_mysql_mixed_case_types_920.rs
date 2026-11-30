//! 9.2.0 — under MySQL, `max(userId)` over a column declared `userId` has
//! the column's type, as in MySQL 9.7.2. SPG kept the declared spelling
//! and folded the reference, so describing the call found no column and
//! answered text; a client read the integer as a string. A string's
//! maximum keeps the column's definition too.

use crate::e2e_mysqlwire_query::{auth_open_mode, column_defs, exec_ok, spawn};

#[test]
fn an_aggregate_over_a_mixed_case_column_keeps_its_type() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create table u (userId int, Amt decimal(5,2))");
    exec_ok(&mut s, "insert into u values (12, 1.5)");
    let ty = |s: &mut std::net::TcpStream, sql: &str| column_defs(s, sql)[0].1;
    let int = ty(&mut s, "select userId from u");
    let dec = ty(&mut s, "select Amt from u");
    for (sql, want) in [
        ("select max(userId) from u", int),
        ("select min(userId) from u", int),
        ("select max(Amt) from u", dec),
    ] {
        assert_eq!(ty(&mut s, sql), want, "{sql}");
    }
    let both = column_defs(&mut s, "select count(*) as Total, max(userId) from u");
    assert_eq!(both[1].1, int);
    // a string's max is defined as the column is, of its length (PG's is text)
    exec_ok(&mut s, "create table w (v varchar(5))");
    let def = |s: &mut std::net::TcpStream, sql: &str| {
        let d = crate::e2e_mysqlwire_column_meta_920::defs(s, sql).remove(0);
        (d.3, d.2)
    };
    assert_eq!(
        def(&mut s, "select max(v) from w"),
        def(&mut s, "select v from w")
    );
}
