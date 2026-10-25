//! 9.2.0 — under MySQL a column or an alias labels its result column as
//! written, as MySQL 9.7.2 does: `select userId as Uid` answers a column
//! `Uid`, and `select userId` one `userId`. SPG folded both to lower case,
//! so a client reading a row by name (`$row['userId']`) found nothing.
//! Names still match whatever their case.

use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};

#[test]
fn a_mysql_label_keeps_its_case() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create table u (userId int, Name varchar(10))");
    exec_ok(&mut s, "insert into u values (2, 'b'), (1, 'a')");
    let labels = crate::e2e_mysqlwire_query::column_names;
    for (sql, want) in [
        ("select * from u", &["userId", "Name"][..]),
        (
            "select userId, USERID, name from u",
            &["userId", "USERID", "name"],
        ),
        (
            "select userId as myAlias, Name as `QuotedAlias`, 1 as One from u",
            &["myAlias", "QuotedAlias", "One"],
        ),
        ("select u.userId, u.Name from u", &["userId", "Name"]),
        (
            "select count(*) as Total, max(userId) from u",
            &["Total", "max(userId)"],
        ),
        ("select userId uid2 from u", &["uid2"]),
        ("select distinct userId from u", &["userId"]),
        // an expression's text, not its last word read as an alias
        (
            "select Name collate utf8mb4_bin from u",
            &["Name collate utf8mb4_bin"],
        ),
    ] {
        assert_eq!(labels(&mut s, sql), want, "{sql}");
    }
    let rows = query_rows(&mut s, "select userId as Uid from u order by uid");
    assert_eq!(rows.len(), 2);
}
