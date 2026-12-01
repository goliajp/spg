//! 9.2.0 — a MySQL view reads the tables its body names without a database
//! in the view's own database, whichever database the session reading it
//! is on, as MySQL 9.7 does: from `vb`, `select * from va.v` reads `va.t`.
//! SPG read the session's database's table of the name, so a view queried
//! from another database answered that database's rows, or an error when
//! its table had no such column.

use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

fn rows(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    (query_rows(s, sql).into_iter())
        .map(|r| {
            let r: Vec<String> = r
                .into_iter()
                .map(|c| c.unwrap_or_else(|| "NULL".into()))
                .collect();
            r.join(" ")
        })
        .collect()
}

#[test]
fn a_view_reads_its_own_databases_tables() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "vd");
    for q in [
        "create database va",
        "create database vb",
        "use va",
        "create table t (i int not null, s varchar(3))",
        "insert into t values (1, 'a'), (2, 'b')",
        "create view v as select i, s from t where i > 0",
        "create view w as select count(*) c from t",
        "create view n as select (select max(i) from t) m, x.i from (select i from t) x \
         where exists (select 1 from t where t.i = x.i)",
        "create view c as with t2 as (select i from t) select i from t2",
        "use vb",
        "create table t (i int not null, s varchar(3))",
        "insert into t values (100, 'z')",
    ] {
        exec_ok(&mut s, q);
    }
    assert_eq!(
        rows(&mut s, "select * from va.v order by i"),
        ["1 a", "2 b"]
    );
    assert_eq!(rows(&mut s, "select c from va.w"), ["2"]);
    assert_eq!(
        rows(&mut s, "select * from va.n order by i"),
        ["2 1", "2 2"]
    );
    assert_eq!(rows(&mut s, "select * from va.c order by i"), ["1", "2"]);
    // the session's own table is still its own
    assert_eq!(rows(&mut s, "select * from t"), ["100 z"]);
    exec_ok(&mut s, "use va");
    assert_eq!(rows(&mut s, "select * from v order by i"), ["1 a", "2 b"]);
}
