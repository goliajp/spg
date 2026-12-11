//! 9.2.0 — a MySQL view whose table was dropped answers 1356 (HY000) in
//! MySQL 9.7.4's words, naming the view and its database. 9.2 development
//! answered 1146 for the missing table, and named the view's database even
//! when the table was another database's.

use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, spawn};

fn invalid(view: &str) -> String {
    format!(
        "View '{view}' references invalid table(s) or column(s) or function(s) or \
         definer/invoker of view lack rights to use them"
    )
}

#[test]
fn a_view_over_a_dropped_table_is_invalid() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create database iva");
    exec_ok(&mut s, "create database ivb");
    exec_ok(&mut s, "use ivb");
    exec_ok(&mut s, "create table t (a int, b int)");
    exec_ok(&mut s, "use iva");
    exec_ok(&mut s, "create view v1 as select a from ivb.t");
    exec_ok(&mut s, "drop table ivb.t");

    for sql in [
        "select * from v1",
        "select a from v1",
        "select * from iva.v1",
    ] {
        let (errno, state, msg) = err_of(&mut s, sql);
        assert_eq!(
            (errno, state.as_str(), msg),
            (1356, "HY000", invalid("iva.v1")),
            "{sql}"
        );
    }

    // read from another database, the view still names its own
    exec_ok(&mut s, "use ivb");
    let (errno, _, msg) = err_of(&mut s, "select * from iva.v1");
    assert_eq!((errno, msg), (1356, invalid("iva.v1")));

    // a missing table read directly is still 1146
    let (errno, _, msg) = err_of(&mut s, "select * from ivb.t");
    assert_eq!((errno, msg.as_str()), (1146, "Table 'ivb.t' doesn't exist"));
}
