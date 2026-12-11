//! 9.2.0 — a MySQL view whose table was dropped answers 1356 (HY000) in
//! MySQL 9.7.4's words, naming the view and its database. 9.2 development
//! answered 1146 for the missing table, and named the view's database even
//! when the table was another database's.

use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_rows, spawn};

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

/// Each statement's (errno, state, text), all at once so one run shows every
/// statement that differs.
fn errors_of(s: &mut std::net::TcpStream, sqls: &[&str]) -> Vec<(String, u16, String, String)> {
    let mut got = Vec::new();
    for sql in sqls {
        let (errno, state, msg) = err_of(s, sql);
        got.push((sql.to_string(), errno, state, msg));
    }
    got
}

fn all_invalid(sqls: &[(&str, &str)]) -> Vec<(String, u16, String, String)> {
    let mut want = Vec::new();
    for (sql, view) in sqls {
        want.push((sql.to_string(), 1356, "HY000".to_string(), invalid(view)));
    }
    want
}

/// MySQL 9.7.4 names the outermost view the statement read, not the one
/// whose body lost its table.
#[test]
fn a_nested_view_names_the_outermost_view() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create database nva");
    exec_ok(&mut s, "create database nvb");
    exec_ok(&mut s, "use nva");
    exec_ok(&mut s, "create table t (a int)");
    exec_ok(&mut s, "create view v1 as select a from t");
    exec_ok(&mut s, "create view v2 as select a from v1");
    exec_ok(&mut s, "create view v3 as select * from v2");
    // from another database, as no view of that one reads the table
    exec_ok(&mut s, "use nvb");
    exec_ok(&mut s, "drop table nva.t");
    exec_ok(&mut s, "use nva");
    let cases = [
        ("select * from v2", "nva.v2"),
        ("select a from v2", "nva.v2"),
        ("select * from v3", "nva.v3"),
        ("select * from v1", "nva.v1"),
    ];
    let sqls: Vec<&str> = cases.iter().map(|c| c.0).collect();
    assert_eq!(errors_of(&mut s, &sqls), all_invalid(&cases));

    exec_ok(&mut s, "use nvb");
    let cases = [("select * from nva.v2", "nva.v2")];
    let sqls: Vec<&str> = cases.iter().map(|c| c.0).collect();
    assert_eq!(errors_of(&mut s, &sqls), all_invalid(&cases));
}

/// Writes through a view whose table was dropped answer 1356 too, naming the
/// view the statement wrote through.
#[test]
fn a_write_through_an_invalid_view_is_1356() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create database dva");
    exec_ok(&mut s, "create database dvb");
    exec_ok(&mut s, "use dva");
    exec_ok(&mut s, "create table t (a int)");
    exec_ok(&mut s, "create view v1 as select a from t");
    exec_ok(&mut s, "create view v2 as select a from v1");
    exec_ok(&mut s, "use dvb");
    exec_ok(&mut s, "drop table dva.t");
    exec_ok(&mut s, "use dva");
    let cases = [
        ("update v1 set a = 1", "dva.v1"),
        ("update v1 set a = 1 where a = 2", "dva.v1"),
        ("delete from v1", "dva.v1"),
        ("delete from v1 where a = 1", "dva.v1"),
        ("insert into v1 values (1)", "dva.v1"),
        ("insert into v1 (a) values (1)", "dva.v1"),
        ("update v2 set a = 1", "dva.v2"),
        ("delete from v2", "dva.v2"),
        ("insert into v2 values (1)", "dva.v2"),
    ];
    let sqls: Vec<&str> = cases.iter().map(|c| c.0).collect();
    assert_eq!(errors_of(&mut s, &sqls), all_invalid(&cases));

    exec_ok(&mut s, "use dvb");
    let cases = [
        ("update dva.v1 set a = 1", "dva.v1"),
        ("delete from dva.v2", "dva.v2"),
        ("insert into dva.v2 values (1)", "dva.v2"),
    ];
    let sqls: Vec<&str> = cases.iter().map(|c| c.0).collect();
    assert_eq!(errors_of(&mut s, &sqls), all_invalid(&cases));

    // the table made again, the views write through to it as before
    exec_ok(&mut s, "use dva");
    exec_ok(&mut s, "create table t (a int)");
    exec_ok(&mut s, "insert into v2 values (5)");
    exec_ok(&mut s, "update v1 set a = 6");
    assert_eq!(query_rows(&mut s, "select * from v2"), [[Some("6".into())]]);
    exec_ok(&mut s, "delete from v2");
    assert_eq!(
        query_rows(&mut s, "select count(*) from t"),
        [[Some("0".into())]]
    );
}

/// MySQL lets a column a view reads be dropped; the view then answers 1356.
#[test]
fn a_view_over_a_dropped_column_is_invalid() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create database cva");
    exec_ok(&mut s, "create database cvb");
    exec_ok(&mut s, "use cva");
    exec_ok(&mut s, "create table t2 (a int, b int)");
    exec_ok(&mut s, "create view w as select a, b from t2");
    exec_ok(&mut s, "create view ws as select * from t2");
    exec_ok(
        &mut s,
        "create view wq as select x.a from t2 x where x.b > 0",
    );
    exec_ok(&mut s, "use cvb");
    exec_ok(&mut s, "alter table cva.t2 drop column b");
    exec_ok(&mut s, "use cva");
    let cases = [
        ("select * from w", "cva.w"),
        ("select a from w", "cva.w"),
        ("select * from ws", "cva.ws"),
        ("update w set a = 1", "cva.w"),
        ("delete from w", "cva.w"),
        ("insert into w (a) values (1)", "cva.w"),
        ("update ws set a = 1", "cva.ws"),
        ("update wq set a = 1", "cva.wq"),
        ("delete from wq", "cva.wq"),
    ];
    let sqls: Vec<&str> = cases.iter().map(|c| c.0).collect();
    assert_eq!(errors_of(&mut s, &sqls), all_invalid(&cases));
}

/// A write through a valid view is not refused as invalid, from its own
/// database or another: the check reads the body's names in the view's
/// database, not the session's.
#[test]
fn a_valid_view_is_not_invalid() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create database wva");
    exec_ok(&mut s, "create database wvb");
    exec_ok(&mut s, "use wva");
    exec_ok(&mut s, "create table t (a int, b int)");
    exec_ok(&mut s, "create view v as select a, b from t");
    exec_ok(
        &mut s,
        "create view vx as select x.a from t x where x.b is null",
    );
    exec_ok(
        &mut s,
        "create view vf as select a, ifnull(b, 0) as z from t",
    );
    exec_ok(&mut s, "create view vn as select a from v");
    exec_ok(
        &mut s,
        "create view vi as select table_name from information_schema.tables",
    );
    for sql in [
        "insert into v values (1, 2)",
        "insert into vx (a) values (3)",
        "insert into vn values (4)",
        "update v set b = 5 where a = 1",
        "update vx set a = 30 where a = 3",
        "update vf set a = 10 where a = 1",
        "update vn set a = 40 where a = 4",
        "delete from vf where z = 5",
    ] {
        exec_ok(&mut s, sql);
    }
    assert_eq!(
        query_rows(&mut s, "select a from t order by a"),
        [[Some("30".into())], [Some("40".into())]]
    );
    let (errno, _, msg) = err_of(&mut s, "delete from vi");
    assert_ne!(errno, 1356, "{msg}");
    // another database has a table of the same name, with other columns
    exec_ok(&mut s, "use wvb");
    exec_ok(&mut s, "create table t (c int)");
    for sql in [
        "insert into wva.v values (1, 2)",
        "insert into wva.vn values (4)",
        "update wva.vx set a = 30",
        "update wva.vf set a = 10",
        "delete from wva.vn",
    ] {
        let (errno, _, msg) = run(&mut s, sql);
        assert_ne!(errno, 1356, "{sql}: {msg}");
    }
}

/// The statement's (errno, text), 0 when it succeeded.
fn run(s: &mut std::net::TcpStream, sql: &str) -> (u16, String, String) {
    crate::e2e_mysqlwire_query::send_query(s, sql);
    let (_seq, pkt) = crate::e2e_mysqlwire_query::read_packet(s);
    match pkt[0] {
        0xff => crate::e2e_mysqlwire_query::err_parts(&pkt),
        0x00 => (0, String::new(), String::new()),
        _ => {
            let _ = crate::e2e_mysqlwire_query::read_rows(s, &pkt);
            (0, String::new(), String::new())
        }
    }
}

/// SPG keeps PostgreSQL's dependency rule for a DROP of a table or column a
/// view of the same database reads, whichever client made the view: the
/// catalog does not record which one did, and a PostgreSQL client's view
/// must not be broken by a MySQL client's DROP.
#[test]
fn a_same_database_drop_under_a_view_is_still_refused() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create database sva");
    exec_ok(&mut s, "use sva");
    exec_ok(&mut s, "create table t (a int, b int)");
    exec_ok(&mut s, "create view v as select a, b from t");
    let (errno, _, _) = err_of(&mut s, "drop table t");
    assert_ne!(errno, 0);
    let (errno, _, _) = err_of(&mut s, "alter table t drop column b");
    assert_ne!(errno, 0);
    assert_eq!(
        query_rows(&mut s, "select count(*) from v"),
        [[Some("0".into())]]
    );
}
