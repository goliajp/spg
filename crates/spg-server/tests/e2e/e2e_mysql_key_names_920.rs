//! 9.2.0 — under MySQL a key declared without a name is named as MySQL
//! 9.7.2 names it: by its first column, then `_2`, `_3`, … past every name
//! before it, in CREATE TABLE as in ALTER TABLE. SPG used PostgreSQL's
//! `t_s_key` / `t_n_idx`. SHOW INDEX lists PRIMARY, then the unique keys
//! as they were made, then the rest; and a KEY's index is not taken for
//! the PRIMARY KEY later added over its column, which hid it.

use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};

fn keys(s: &mut std::net::TcpStream, table: &str) -> Vec<String> {
    let rows = query_rows(s, &format!("show index from {table}"));
    let mut out: Vec<String> = Vec::new();
    for row in rows {
        let (non_unique, key) = (row[1].clone().unwrap(), row[2].clone().unwrap());
        let entry = format!("{key}:{non_unique}");
        if out.last() != Some(&entry) {
            out.push(entry);
        }
    }
    out
}

#[test]
fn an_unnamed_mysql_key_is_named_as_mysql_names_it() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "create table t (id int, s varchar(20), n int, unique (s), key (n), unique (s, n), \
         unique key (n, id))",
        "alter table t add unique (s)",
        "alter table t add index (s)",
        "alter table t add unique (id)",
        "create table u (id int unique, s varchar(20) unique)",
        "alter table u add unique (s)",
        "create table w (a int, unique (a), unique (a), primary key (a))",
        "create table x (a int, c int, key (c))",
        "alter table x add primary key (c)",
        "create table t2 (id int, s varchar(20), n int)",
        "alter table t2 add unique (s)",
        "alter table t2 add unique (s)",
        "alter table t2 add unique key (s, n)",
        "alter table t2 add unique (n)",
        "alter table t2 add index (n)",
    ] {
        exec_ok(&mut s, sql);
    }
    assert_eq!(
        keys(&mut s, "t"),
        ["s:0", "s_2:0", "n_2:0", "s_3:0", "id:0", "n:1", "s_4:1"]
    );
    assert_eq!(keys(&mut s, "u"), ["id:0", "s:0", "s_2:0"]);
    assert_eq!(keys(&mut s, "w"), ["PRIMARY:0", "a:0", "a_2:0"]);
    assert_eq!(keys(&mut s, "x"), ["PRIMARY:0", "c:1"]);
    assert_eq!(
        keys(&mut s, "t2"),
        ["s:0", "s_2:0", "s_3:0", "n:0", "n_2:1"]
    );
}
