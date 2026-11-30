//! 9.2.0 — under MySQL a key declared without a name is named as MySQL
//! 9.7.2 names it: by its first column, then `_2`, `_3`, … past every name
//! before it, in CREATE TABLE as in ALTER TABLE. SPG used PostgreSQL's
//! `t_s_key` / `t_n_idx`. A KEY's index is not taken for the PRIMARY KEY
//! later added over its column, which hid it. SHOW INDEX lists the keys in
//! the order MySQL's last DDL on the table sorted them, across a restart.

use crate::common;
use crate::e2e_mysqlwire_query::{
    auth_open_mode, auth_open_mode_with_db, exec_ok, query_rows, spawn,
};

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

fn order(s: &mut std::net::TcpStream, table: &str) -> String {
    let named = keys(s, table)
        .into_iter()
        .map(|k| k.split(':').next().unwrap().to_owned());
    named.collect::<Vec<_>>().join(",")
}

/// The orders are MySQL 9.7's: the keys a table had keep their order ahead of
/// the statement's own, and a key over a column only a later PRIMARY KEY
/// makes NOT NULL sorts as nullable until the next DDL.
#[test]
fn mysql_lists_keys_in_the_order_its_last_ddl_sorted_them() {
    let dir = crate::e2e_table_locks_920::unique_dir();
    let spawn = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .with_pgwire()
            .with_mysqlwire()
            .spawn();
        (common::ChildGuard(raw), addrs)
    };
    let (mut guard, mut addrs) = spawn();
    let mut s = auth_open_mode_with_db(&addrs.mysqlwire.clone().expect("mysql"), "app");
    for sql in [
        "create table x (a int, b int not null, c int, key (c), unique (a), unique (b))",
        "create unique index ux on x (c)",
        "alter table x add unique (a, c)",
        "create index kx on x (a)",
        "alter table x add primary key (c)",
        "create table y (a int, b int, d varchar(10) not null, unique (a), unique (b), \
         key (a), unique (d(3)), unique (d), primary key (b))",
        "create table y2 (a int, b int, primary key (b), unique (b), unique (a))",
        "create table y3 (a int, b int, x int not null, unique (a), unique (b, x))",
        "alter table y3 add primary key (b), add unique (b)",
        "create table r1 (x int, unique (b), b int primary key, a int not null, unique (a))",
        "create table r3 (x int, a int not null, unique (b), unique (a), b int, primary key (b))",
        "drop index b on r3",
        "create table g (a int, t text, fulltext key (t), key (a))",
        "create table p (d varchar(10) not null, unique (d(3)))",
        "alter table p add unique (d)",
    ] {
        exec_ok(&mut s, sql);
    }
    let want = [
        ("x", "PRIMARY,b,a,ux,a_2,c,kx"),
        ("y", "PRIMARY,d_2,d,a,b,a_2"),
        ("y2", "PRIMARY,b,a"),
        ("y3", "PRIMARY,b_2,a,b"),
        ("r1", "PRIMARY,b,a"),
        ("r3", "PRIMARY,a"),
        ("p", "d_2,d"),
    ];
    for (t, order_of) in want {
        assert_eq!(order(&mut s, t), order_of, "{t}");
    }
    assert!(
        order(&mut s, "g").starts_with("a,"),
        "a full-text key comes last"
    );
    for checkpoint in [false, true] {
        if checkpoint {
            let mut p = crate::e2e_table_locks_920::connect(&addrs.pgwire.clone().expect("pg"));
            crate::e2e_table_locks_920::ok(&mut p, "CHECKPOINT");
        }
        let _ = guard.0.kill();
        let _ = guard.0.wait();
        (guard, addrs) = spawn();
        s = auth_open_mode_with_db(&addrs.mysqlwire.clone().expect("mysql"), "app");
        assert_eq!(order(&mut s, "x"), want[0].1, "checkpoint {checkpoint}");
    }
    // the next DDL sorts ux, over a column the primary key made NOT NULL, ahead of a
    exec_ok(&mut s, "create index k2 on x (b)");
    assert_eq!(order(&mut s, "x"), "PRIMARY,b,ux,a,a_2,c,kx,k2");
    // a renamed key keeps its place; a DROP INDEX sorts the rest again
    exec_ok(&mut s, "alter table x rename index c to c9");
    assert_eq!(order(&mut s, "x"), "PRIMARY,b,ux,a,a_2,c9,kx,k2");
    exec_ok(&mut s, "drop index b_2 on y3");
    assert_eq!(order(&mut s, "y3"), "PRIMARY,b,a");
}
